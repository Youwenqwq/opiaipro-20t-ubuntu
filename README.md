# Orange Pi AI Pro 20T — Ubuntu Minimal Image Builder

为 **Orange Pi AI Pro 20T（Ascend 310B1）** 构建纯净、可复现的 **Ubuntu 24.04.5 LTS（Noble）** / **Ubuntu 26.04.1 LTS（Resolute）** Minimal 系统镜像。

本仓库不包含任何华为闭源二进制文件或预编译内核模块；构建脚本会直接从官方 `20250922` 镜像提取必要的底层驱动与内核头文件，并在容器内现场编译 Linux 原生温度/风扇驱动。

## 特性

- **双 LTS 版本支持（24.04.5 / 26.04.1）**：保留原厂 `5.10.0+` 内核与 Ascend 310B1 25.2.0 驱动栈，完整支持 `npu-smi`、CANN 9.2.5、24GB 统一内存、Hugepages 与 TEE/TS 固件。构建 26.04 时自动原位修补 `dt.img`（启用纯 `cgroup2fs` 并重算 3 段 SHA-256 校验和）。
- **极致精简**：无桌面、无 Snap、无预装 Conda/CANN；约 200 个基础包，rootfs 实占约 710 MiB，空载内存约 550~580 MiB，压缩后 `.img.xz` 约 293 MB。
- **修复原厂已知问题**：
  - **Linux 原生温度与风扇驱动 (`opiai_hwmon.ko`)**：构建时从 `patches/opiai_hwmon/` 现场编译，直接读取 LPM3 共享内存（`0x03120000`）与硬件 PWM 通道 2，暴露标准 `/sys/class/thermal/thermal_zone0/temp` 和 `/sys/class/hwmon`（`temp1..5_input`、`pwm1`、`pwm1_enable`），零华为驱动依赖、0.00 Load 占用，在 NPU 模式与纯 ARM 盒子模式下均可自动温控。
  - **移除 `p3 /exchange` 挂载坑**：避免扩容或固件吞分区导致开机进入 emergency mode。
  - **干净的网络与校时**：原生 `systemd-networkd` + Netplan，双 2.5GbE（`eth0`/`eth1`）自动 DHCP，`usb0` 不抢默认路由；内置 `systemd-timesyncd` 解决断电 RTC 时间回退。
- **发行版规范**：
  - 4 个华为驱动账户（`HwHiAiUser` / `HwSysUser` / `HwDmUser` / `HwBaseUser`）收口为不可登录服务账户，提供标准单用户 `ubuntu` / `ubuntu`（首次登录强制修改密码，已加入 `sudo` 与 NPU 设备组）。
  - 首次开机自动扩容根分区至整张 TF 卡 / NVMe（`opiai-firstboot-resize.service`）。
  - 首次开机自动生成独立 SSH 主机密钥（`opiai-ssh-keygen.service`）。
- **脱离板子构建**：在任意 x86_64 Linux 上通过 Docker（`--platform linux/arm64`）一键产出，无需活板子与宿主机 `sudo`。

## 前提条件

- 仅适配 **7.3 Linux 固件**（不适配 OpenHarmony 7.6 固件）。
- 宿主机已安装：`docker`、`sgdisk`（`gdisk`）、`debugfs`（`e2fsprogs`）、`xz`。
- 先从 Orange Pi 官方网盘下载 `20250922` 版的 Ubuntu 22.04 镜像（minimal 或 desktop 均可，推荐体积更小的 `opiaipro_20t_ubuntu22.04_minimal_aarch64_20250922.img.xz`）：
  - 官方百度网盘：https://pan.baidu.com/s/1lq4cRpjmN_zWIjsY3JgXcg?pwd=2y6m

## 构建步骤

```bash
# 构建 Ubuntu 24.04.5 LTS（默认，使用官方 Ubuntu 源）
./build.sh /path/to/opiaipro_20t_ubuntu22.04_minimal_aarch64_20250922.img.xz

# 国内加速构建 Ubuntu 24.04.5 LTS 并输出 .img.xz 与 .sha256（最终镜像会自动还原为官方 Ubuntu 源）
./build.sh /path/to/opiaipro_20t_ubuntu22.04_minimal_aarch64_20250922.img.xz --mirror ustc --compress

# 构建 Ubuntu 26.04.1 LTS（自动原位修补 dt.img 启用纯 cgroup v2，已实测通过 CANN 9.2.5 + Python 3.14）
./build.sh --release 26.04 --mirror ustc --compress
```

首次运行会自动将提取的驱动资产缓存到 `vendor/`，后续重打镜像可直接省略官方镜像路径。

构建产物位于 `out/`：
- `out/opiaipro_20t_ubuntu24.04_minimal_arm64.img`（或 `ubuntu26.04`）
- `out/opiaipro_20t_ubuntu24.04_minimal_arm64.img.xz`（启用 `--compress` 时）
- `out/opiaipro_20t_ubuntu24.04_minimal_arm64.img.xz.sha256`

## 烧录与首次登录

1. 写入 TF 卡或 NVMe SSD（替换 `/dev/sdX` 为目标设备）：
   ```bash
   xzcat out/opiaipro_20t_ubuntu24.04_minimal_arm64.img.xz | sudo dd of=/dev/sdX bs=4M status=progress conv=fsync
   ```
2. 上电开机，首次启动会自动扩容根分区并生成 SSH 主机密钥。
3. 使用 `ssh ubuntu@<板子IP>` 登录（初始密码 `ubuntu`，首次登录会强制修改密码）。
4. 验证 NPU、原生温度与风扇驱动：
   ```bash
   npu-smi info
   cat /sys/class/thermal/thermal_zone0/temp
   dmesg | grep opiai_hwmon
   ```

## 已知现象

- **`npu-smi info` 显示 `Health: Alarm`（错误码 `0x80E3A203`）**：由于 Orange Pi AI Pro 20T 未焊接电流采样芯片，LPM 驱动读不到电流时会报告 `The function of obtaining the current is abnormal`（`Power(W)` 恒为 `0.0`），属硬件设计导致的无害误报，不影响 NPU 功能。镜像默认保持原厂告警配置不变；如需屏蔽该误报，可执行以下命令后重启：
  ```bash
  sudo sed -i 's/^0x80E3A203 2$/0x80E3A203 0/' /var/dms_events_conf.lst
  sudo reboot
  ```
- **无风扇 RPM 转速读数**：尽管开发板使用 4pin 风扇接口（原理图 `J2500` Pin 2 规划经 `D8101`/`R2521` 接入 `GPIO0_24` / `PWM0_DET`），但实板 BOM 未贴装测速路径元件（满速与拔除风扇下引脚均恒为低电平、无脉冲输入），因此 `opiai_hwmon` 仅暴露 5 路实时温度与 `pwm1` 调速接口。
- **空载 `load average` 约 15~16**：华为闭源驱动模块中有十余个后台内核线程处于 `TASK_UNINTERRUPTIBLE`（D 态）等待，会被 Linux 计入 `load average`，实际 CPU 处于空闲状态。如果暂时不需要 NPU、想把它当纯 ARM 盒子使用，可通过内置的 `opiai-npu` 工具无损切换模式：
  ```bash
  sudo opiai-npu off && sudo reboot   # 纯 ARM 盒子模式：释放全部 4 核、可用内存 ~22 GiB、Load 降至 ~1.0、开机 ~7s
  sudo opiai-npu on  && sudo reboot   # 恢复完整 Ascend 310B1 NPU 模式
  opiai-npu status                    # 查看当前模式、CPU 亲和性、Load 与内存
  ```

## 目录结构

```text
.
├── build.sh                         # 一键构建入口
├── scripts/
│   ├── extract_vendor.sh            # 从官方 .img.xz 提取引导区、驱动包与内核头文件
│   ├── build_p2_in_container.sh     # 容器内构建 Ubuntu 24.04/26.04 rootfs 并现场编译 opiai_hwmon.ko
│   ├── patch_dt_cgroupv2.py         # Ubuntu 26.04 专用：原位启用 dt.img cgroup v2 并重算 3 段 SHA-256
│   └── assemble_img.sh              # 宿主机免 sudo 拼装镜像、动态匹配 PARTUUID 与 GPT 校验
├── patches/opiai_hwmon/             # GPL-2.0 Linux 原生 hwmon/thermal/PWM 风扇驱动源码
└── rootfs-overlay/                  # 声明式系统配置（Netplan、fstab、systemd units）
```

## License

- 本仓库构建脚本与配置采用 MIT License。
- `patches/opiai_hwmon/` 为独立实现的 Linux 内核模块，采用 **GPL-2.0** 协议。
- 从官方镜像提取的华为昇腾驱动与固件资产归其原版权方所有，不随本仓库分发。
