# `vendor-5.10` Profile Notes (Ascend 310B1 NPU)

`vendor-5.10` 保留原厂 `5.10.0+` 内核与 Ascend 310B1 `25.2.0` 驱动栈，支持 `npu-smi`、CANN `9.2.5`、24 GiB 统一内存与 Hugepages。

## 特性

- **Linux 原生温度与风扇驱动 (`opiai_hwmon.ko`)**：构建时从 `profiles/vendor-5.10/opiai_hwmon/` 现场编译，直接读取 LPM3 共享内存（`0x03120000`）与硬件 PWM，暴露 `/sys/class/thermal/thermal_zone0/temp` 和 `/sys/class/hwmon`，0.00 Load 占用，NPU 模式与纯 ARM 盒子模式下均可自动温控。
  - `opiai-hwmon.service` 已带有 `ConditionPathExists=!/sys/bus/platform/devices/hi1910b-hwmon`，在切换至主线 7.3 内核时会自动跳过加载。
- **Ubuntu 26.04 cgroup v2 适配**：使用 `--release 26.04` 时，`scripts/patch_dt_cgroupv2.py` 会原位将 `dt.img` 的 `bootargs` 改为 `systemd.unified_cgroup_hierarchy=1` 并重算 3 段 SHA-256 校验和。
- **极简纯净**：无桌面、无 Snap、无预装 Conda/CANN，移除 `p3 /exchange` 挂载坑，内置 `systemd-timesyncd` 与通配 Netplan（同时兼容 5.10 `eth*` 与 7.3 `enP*` 网卡命名）。

## 常用验证

```bash
npu-smi info
cat /sys/class/thermal/thermal_zone0/temp
dmesg | grep opiai_hwmon
```

## 已知现象

- **`npu-smi info` 显示 `Health: Alarm`（错误码 `0x80E3A203`）**：Orange Pi AI Pro 20T 未焊接电流采样芯片，LPM 驱动读不到电流时会报告该无害误报（`Power(W)` 恒为 `0.0`）。如需静默：
  ```bash
  sudo sed -i 's/^0x80E3A203 2$/0x80E3A203 0/' /var/dms_events_conf.lst
  sudo reboot
  ```
- **无风扇 RPM 转速读数**：实板 BOM 未贴装测速路径元件（`GPIO0_24` / `PWM0_DET` 恒为低电平），仅暴露 5 路温度与 `pwm1` 调速。
- **空载 `load average` 约 15~16**：闭源驱动内有十余个后台内核线程处于 D 态等待，实际 CPU 空闲。如暂时不用 NPU，可用内置 `opiai-npu` 切换：
  ```bash
  sudo opiai-npu off && sudo reboot   # 纯 ARM 盒子模式：4 核全开、可用内存 ~22 GiB、Load ~1.0
  sudo opiai-npu on  && sudo reboot   # 恢复 Ascend 310B1 NPU 模式
  opiai-npu status
  ```
