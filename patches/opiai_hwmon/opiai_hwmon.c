// SPDX-License-Identifier: GPL-2.0
/*
 * Linux native hwmon + thermal_zone + PWM fan driver for Orange Pi AI Pro 20T
 * (Huawei Ascend 310B1).
 *
 * Reads real-time SoC temperatures directly from the LPM3 MCU shared memory
 * region (0x03120000, magic "LPSM") and drives the hardware PWM channel 2
 * controller (0xC4080000) via standard MMIO. Zero dependency on Ascend NPU
 * kernel modules, works identically in both NPU mode and Pure ARM Box mode.
 */

#include <linux/hwmon.h>
#include <linux/io.h>
#include <linux/kernel.h>
#include <linux/module.h>
#include <linux/mutex.h>
#include <linux/platform_device.h>
#include <linux/thermal.h>
#include <linux/workqueue.h>

#define DRV_NAME "opiai_hwmon"

/* LPM3 shared memory (populated by LPM3 firmware from early boot) */
#define LPM_SHM_PHY_ADDR	0x03120000UL
#define LPM_SHM_SIZE		0x2000UL
#define LPM_SHM_MAGIC		0x4c50534dU /* "LPSM" */
#define LPM_SHM_MAX_ENTRIES	32U
#define LPM_ENTRY_TYPE_TEMP	0U

/* Ascend 310B1 AO PWM & IOMUX registers */
#define PWM_PHY_ADDR		0xC4080000UL
#define PWM_PHY_SIZE		0x1000UL
#define IOCFG_PHY_ADDR		0xC4000000UL
#define IOCFG_PHY_SIZE		0x1000UL

#define PWM_REG_CHEN		0x000
#define PWM_CHEN_OFF		0x0000
#define PWM_CHEN_ON		0x100F
#define PWM_REG_PRD0		0x008
#define PWM_REG_PWL0		0x00C

#define PWM_FAN_CHANNEL		2U
#define PWM_CH_BASE		0x008U
#define PWM_CH_STRIDE		0x00CU
#define PWM_CYCLE_NUM		10000U
#define PWM_IOCFG_CH2_OFFSET	0x0CCU /* 0xBC + 2*4 + 8 (skip PMPWM0/1) */

#define POLL_INTERVAL_MS	2000U
#define HYSTERESIS_C		3
#define DEFAULT_DUTY_PCT	35U

struct lpm_shm_entry {
	u32 type;
	u32 offset;
	u32 len;
};

struct opiai_hwmon_data {
	struct platform_device *pdev;
	struct device *hwmon_dev;
	struct thermal_zone_device *tz_dev;
	struct delayed_work poll_work;
	struct mutex lock;

	void __iomem *lpm_base;
	void __iomem *pwm_base;
	void __iomem *iocfg_base;

	u32 temp_offset;
	u32 temp_count;

	u8 pwm_enable;		/* 1 = manual, 2 = auto */
	u8 cur_pct;		/* 0..100 */
	int last_auto_temp_c;
};

static struct platform_device *opiai_pdev;

static const char * const temp_labels[] = {
	"soc_max",
	"tz_io",
	"tz_cpu",
	"tz_mata",
	"tz_aic",
};

/* Map hwmon temp channel index -> LPM sharemem s16 slot index */
static const u8 temp_slot_map[] = { 0, 4, 5, 6, 7 };

static int lpm_locate_temp_table(struct opiai_hwmon_data *d)
{
	u32 magic, entry_num, i;

	magic = readl(d->lpm_base + 0);
	if (magic != LPM_SHM_MAGIC) {
		dev_warn(&d->pdev->dev, "unexpected LPM sharemem magic: 0x%08x\n", magic);
		return -ENODEV;
	}

	entry_num = readl(d->lpm_base + 8);
	if (entry_num > LPM_SHM_MAX_ENTRIES)
		entry_num = LPM_SHM_MAX_ENTRIES;

	for (i = 0; i < entry_num; i++) {
		u32 off = 12U + i * sizeof(struct lpm_shm_entry);
		u32 etype = readl(d->lpm_base + off);
		u32 eoff  = readl(d->lpm_base + off + 4);
		u32 elen  = readl(d->lpm_base + off + 8);

		if (etype == LPM_ENTRY_TYPE_TEMP &&
		    eoff + elen <= LPM_SHM_SIZE && elen >= 16) {
			d->temp_offset = eoff;
			d->temp_count = elen / sizeof(s16);
			return 0;
		}
	}

	dev_warn(&d->pdev->dev, "LPM temperature entry not found\n");
	return -ENOENT;
}

static int lpm_read_temp_c(struct opiai_hwmon_data *d, int channel, int *temp_c)
{
	u8 slot;
	s16 val;

	if (!d->temp_count || channel < 0 || channel >= ARRAY_SIZE(temp_slot_map))
		return -EINVAL;

	slot = temp_slot_map[channel];
	if (slot >= d->temp_count)
		return -EINVAL;

	val = (s16)readw(d->lpm_base + d->temp_offset + slot * sizeof(s16));
	if (val <= -40 || val >= 150)
		return -EIO;

	*temp_c = (int)val;
	return 0;
}

static void pwm_hw_init(struct opiai_hwmon_data *d)
{
	/* Configure AO IOMUX for PWM channel 2 */
	writel(0, d->iocfg_base + PWM_IOCFG_CH2_OFFSET);

	/* Initialize PWM controller */
	writel(PWM_CHEN_OFF, d->pwm_base + PWM_REG_CHEN);
	writel(0, d->pwm_base + PWM_REG_PRD0);
	writel(0, d->pwm_base + PWM_REG_PWL0);
	writel(PWM_CHEN_ON, d->pwm_base + PWM_REG_CHEN);
}

static void pwm_hw_set_pct(struct opiai_hwmon_data *d, u8 pct)
{
	u32 base = PWM_CH_BASE + PWM_FAN_CHANNEL * PWM_CH_STRIDE;
	u32 high_tick;

	if (pct > 100)
		pct = 100;

	high_tick = (u32)pct * 100U;
	if (high_tick == 0)
		high_tick = 100U; /* hardware minimum */

	writel(PWM_CYCLE_NUM, d->pwm_base + base);
	writel(0, d->pwm_base + base + 4);
	writel(high_tick, d->pwm_base + base + 8);
	d->cur_pct = pct;
}

static u8 pwm_hw_get_pct(struct opiai_hwmon_data *d)
{
	u32 base = PWM_CH_BASE + PWM_FAN_CHANNEL * PWM_CH_STRIDE;
	u32 high_tick = readl(d->pwm_base + base + 8);
	u32 pct = high_tick / 100U;

	return pct > 100U ? 100U : (u8)pct;
}

static u8 compute_auto_pct(int temp_c)
{
	if (temp_c < 45)
		return 30;
	if (temp_c < 60)
		return (u8)(30 + ((temp_c - 45) * 25) / 15); /* 30% -> 55% */
	if (temp_c < 75)
		return (u8)(55 + ((temp_c - 60) * 45) / 15); /* 55% -> 100% */
	return 100;
}

static void opiai_fan_poll_work(struct work_struct *work)
{
	struct opiai_hwmon_data *d =
		container_of(work, struct opiai_hwmon_data, poll_work.work);
	int temp_c = 0;

	mutex_lock(&d->lock);
	if (d->pwm_enable == 2 && lpm_read_temp_c(d, 0, &temp_c) == 0) {
		int diff = temp_c - d->last_auto_temp_c;

		if (d->last_auto_temp_c < 0 || diff >= HYSTERESIS_C ||
		    diff <= -HYSTERESIS_C || temp_c >= 75) {
			u8 target = compute_auto_pct(temp_c);

			if (target != d->cur_pct)
				pwm_hw_set_pct(d, target);
			d->last_auto_temp_c = temp_c;
		}
	}
	mutex_unlock(&d->lock);

	schedule_delayed_work(&d->poll_work, msecs_to_jiffies(POLL_INTERVAL_MS));
}

/* --- Linux thermal_zone interface --- */

static int opiai_tz_get_temp(struct thermal_zone_device *tz, int *temp_mc)
{
	struct opiai_hwmon_data *d = tz->devdata;
	int temp_c, ret;

	ret = lpm_read_temp_c(d, 0, &temp_c);
	if (ret)
		return ret;
	*temp_mc = temp_c * 1000;
	return 0;
}

static struct thermal_zone_device_ops opiai_tz_ops = {
	.get_temp = opiai_tz_get_temp,
};

/* --- Linux hwmon interface --- */

static umode_t opiai_hwmon_is_visible(const void *drvdata,
				      enum hwmon_sensor_types type,
				      u32 attr, int channel)
{
	switch (type) {
	case hwmon_temp:
		if (attr == hwmon_temp_input || attr == hwmon_temp_label)
			return 0444;
		break;
	case hwmon_pwm:
		if (attr == hwmon_pwm_input || attr == hwmon_pwm_enable)
			return 0644;
		break;
	default:
		break;
	}
	return 0;
}

static int opiai_hwmon_read(struct device *dev, enum hwmon_sensor_types type,
			    u32 attr, int channel, long *val)
{
	struct opiai_hwmon_data *d = dev_get_drvdata(dev);
	int temp_c, ret;

	switch (type) {
	case hwmon_temp:
		if (attr != hwmon_temp_input)
			return -EOPNOTSUPP;
		ret = lpm_read_temp_c(d, channel, &temp_c);
		if (ret)
			return ret;
		*val = temp_c * 1000L;
		return 0;
	case hwmon_pwm:
		mutex_lock(&d->lock);
		if (attr == hwmon_pwm_input)
			*val = (long)((pwm_hw_get_pct(d) * 255U + 50U) / 100U);
		else if (attr == hwmon_pwm_enable)
			*val = d->pwm_enable;
		else {
			mutex_unlock(&d->lock);
			return -EOPNOTSUPP;
		}
		mutex_unlock(&d->lock);
		return 0;
	default:
		return -EOPNOTSUPP;
	}
}

static int opiai_hwmon_read_string(struct device *dev,
				   enum hwmon_sensor_types type,
				   u32 attr, int channel, const char **str)
{
	if (type == hwmon_temp && attr == hwmon_temp_label &&
	    channel >= 0 && channel < ARRAY_SIZE(temp_labels)) {
		*str = temp_labels[channel];
		return 0;
	}
	return -EOPNOTSUPP;
}

static int opiai_hwmon_write(struct device *dev, enum hwmon_sensor_types type,
			     u32 attr, int channel, long val)
{
	struct opiai_hwmon_data *d = dev_get_drvdata(dev);

	if (type != hwmon_pwm)
		return -EOPNOTSUPP;

	mutex_lock(&d->lock);
	if (attr == hwmon_pwm_input) {
		u8 pct;

		if (val < 0 || val > 255) {
			mutex_unlock(&d->lock);
			return -EINVAL;
		}
		pct = (u8)((val * 100L + 127L) / 255L);
		d->pwm_enable = 1; /* writing pwm1 switches to manual mode */
		pwm_hw_set_pct(d, pct);
	} else if (attr == hwmon_pwm_enable) {
		if (val != 1 && val != 2) {
			mutex_unlock(&d->lock);
			return -EINVAL;
		}
		d->pwm_enable = (u8)val;
		if (d->pwm_enable == 2) {
			int temp_c;

			d->last_auto_temp_c = -100;
			if (lpm_read_temp_c(d, 0, &temp_c) == 0) {
				pwm_hw_set_pct(d, compute_auto_pct(temp_c));
				d->last_auto_temp_c = temp_c;
			}
		}
	} else {
		mutex_unlock(&d->lock);
		return -EOPNOTSUPP;
	}
	mutex_unlock(&d->lock);
	return 0;
}

static const struct hwmon_channel_info *opiai_hwmon_info[] = {
	HWMON_CHANNEL_INFO(temp,
			   HWMON_T_INPUT | HWMON_T_LABEL,
			   HWMON_T_INPUT | HWMON_T_LABEL,
			   HWMON_T_INPUT | HWMON_T_LABEL,
			   HWMON_T_INPUT | HWMON_T_LABEL,
			   HWMON_T_INPUT | HWMON_T_LABEL),
	HWMON_CHANNEL_INFO(pwm, HWMON_PWM_INPUT | HWMON_PWM_ENABLE),
	NULL
};

static const struct hwmon_ops opiai_hwmon_ops = {
	.is_visible = opiai_hwmon_is_visible,
	.read = opiai_hwmon_read,
	.read_string = opiai_hwmon_read_string,
	.write = opiai_hwmon_write,
};

static const struct hwmon_chip_info opiai_chip_info = {
	.ops = &opiai_hwmon_ops,
	.info = opiai_hwmon_info,
};

static int opiai_hwmon_probe(struct platform_device *pdev)
{
	struct opiai_hwmon_data *d;
	int temp_c;

	d = devm_kzalloc(&pdev->dev, sizeof(*d), GFP_KERNEL);
	if (!d)
		return -ENOMEM;

	d->pdev = pdev;
	mutex_init(&d->lock);
	d->pwm_enable = 2; /* automatic thermal control by default */
	d->last_auto_temp_c = -100;

	d->lpm_base = devm_ioremap(&pdev->dev, LPM_SHM_PHY_ADDR, LPM_SHM_SIZE);
	d->pwm_base = devm_ioremap(&pdev->dev, PWM_PHY_ADDR, PWM_PHY_SIZE);
	d->iocfg_base = devm_ioremap(&pdev->dev, IOCFG_PHY_ADDR, IOCFG_PHY_SIZE);
	if (!d->lpm_base || !d->pwm_base || !d->iocfg_base)
		return -ENOMEM;

	lpm_locate_temp_table(d);
	pwm_hw_init(d);
	if (lpm_read_temp_c(d, 0, &temp_c) == 0) {
		pwm_hw_set_pct(d, compute_auto_pct(temp_c));
		d->last_auto_temp_c = temp_c;
	} else {
		pwm_hw_set_pct(d, DEFAULT_DUTY_PCT);
	}

	platform_set_drvdata(pdev, d);

	d->hwmon_dev = devm_hwmon_device_register_with_info(&pdev->dev,
							    DRV_NAME, d,
							    &opiai_chip_info,
							    NULL);
	if (IS_ERR(d->hwmon_dev))
		return PTR_ERR(d->hwmon_dev);

	if (d->temp_count > 0) {
		d->tz_dev = thermal_zone_device_register("ascend310b_soc",
							 0, 0, d,
							 &opiai_tz_ops,
							 NULL, 0, 0);
		if (IS_ERR(d->tz_dev)) {
			dev_warn(&pdev->dev, "thermal_zone register failed: %ld\n",
				 PTR_ERR(d->tz_dev));
			d->tz_dev = NULL;
		}
	}

	INIT_DELAYED_WORK(&d->poll_work, opiai_fan_poll_work);
	schedule_delayed_work(&d->poll_work, msecs_to_jiffies(POLL_INTERVAL_MS));

	dev_info(&pdev->dev, "initialized (temp=%dC, pwm=%u%%, mode=auto)\n",
		 d->last_auto_temp_c, d->cur_pct);
	return 0;
}

static int opiai_hwmon_remove(struct platform_device *pdev)
{
	struct opiai_hwmon_data *d = platform_get_drvdata(pdev);

	cancel_delayed_work_sync(&d->poll_work);
	if (d->tz_dev)
		thermal_zone_device_unregister(d->tz_dev);
	return 0;
}

static struct platform_driver opiai_hwmon_driver = {
	.probe = opiai_hwmon_probe,
	.remove = opiai_hwmon_remove,
	.driver = {
		.name = DRV_NAME,
	},
};

static int __init opiai_hwmon_init(void)
{
	int ret;

	ret = platform_driver_register(&opiai_hwmon_driver);
	if (ret)
		return ret;

	opiai_pdev = platform_device_register_simple(DRV_NAME, -1, NULL, 0);
	if (IS_ERR(opiai_pdev)) {
		platform_driver_unregister(&opiai_hwmon_driver);
		return PTR_ERR(opiai_pdev);
	}
	return 0;
}

static void __exit opiai_hwmon_exit(void)
{
	platform_device_unregister(opiai_pdev);
	platform_driver_unregister(&opiai_hwmon_driver);
}

module_init(opiai_hwmon_init);
module_exit(opiai_hwmon_exit);

MODULE_LICENSE("GPL");
MODULE_AUTHOR("Youwenqwq");
MODULE_DESCRIPTION("Linux native hwmon/thermal/PWM fan driver for Orange Pi AI Pro 20T");
