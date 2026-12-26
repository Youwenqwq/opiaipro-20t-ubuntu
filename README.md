# Orange Pi AI Pro 20T — Ubuntu Image Builder

为 **Orange Pi AI Pro 20T（Hi1910B / Ascend 310B1）** 构建纯净、可复现的 **Ubuntu 24.04.5 LTS** / **Ubuntu 26.04.1 LTS** 系统镜像，支持两条内核路线：

- **`vendor-5.10`（默认）**：保留原厂 Linux `5.10.0+` 内核与 Ascend 310B1 25.2.0 驱动栈，完整支持 NPU 与 CANN 9.2.5。
- **`mainline-7.3`**：基于 [linux-hi1910b](https://github.com/Youwenqwq/linux-hi1910b) 的**主线 Linux 7.3 LTS**，root filesystem **零华为闭源驱动/模块**，面向日常桌面、硬件编解码与虚拟化场景。

本仓库本身不包含任何华为闭源二进制文件或预编译内核模块；`boot_head.bin`（及 `vendor-5.10` 所需的 NPU 驱动包）在构建时从你本地提供的官方 `20250922` 镜像提取。

## 路线对比与主线 7.3 简明功能矩阵

| 维度 / 硬件能力 | `vendor-5.10`（NPU） | `mainline-7.3`（主线） |
|---|---|---|
| 内核版本 | 原厂 `5.10.0+` | 主线 **Linux `7.3.11` LTS** |
| rootfs 闭源驱动 | 含 Ascend 310B1 25.2.0 驱动 | **零华为闭源驱动** |
| CPU / 虚拟化 | 4 核（NPU 模式保留 1 核给 AICPU） | 4 核 EL2 + **KVM** (`/dev/kvm`) + PMUv3 |
| 内存 / CMA | 24 GiB 统一内存 + Hugepages | 24 GiB（精简 **256 MiB CMA**，DVPP 走 SMMUv3 零 CMA） |
| **DaVinci NPU / CANN** | **支持**（`npu-smi`、CANN 9.2.5） | 不支持（留存在 NVMe 备槽） |
| GPU (ARM Mali-G52) | 闭源方案 | 主线 **`panfrost`**（Mesa OpenGL ES 3.1） |
| HDMI 显示 | 基础输出 | **双屏原生 HDMI**（HDMI0 4K60 / 1080p120 + HDMI1 1080p60）、`G2` 硬件光标、10-bit Deep Color |
| 硬件视频解码 (VDEC) | 闭源 DVPP | **4 核 V4L2 Stateless 池**（H.264 / HEVC 8-bit & 10-bit `P010`，零 CMA，57/57 合规） |
| 硬件视频编码 (VENC) | 闭源 DVPP | **3 核 V4L2 Stateful 池**（H.264 / HEVC Main，零 CMA，48/48 合规） |
| 音频（3.5mm / HDMI0） | 原厂驱动 | 主线 ASoC `hi1910b` + ALSA UCM2 切换（0 XRUN） |
| 网络 / USB / SD / 低速总线 | 支持 | NVMe、双 2.5GbE (`r8169`)、USB 3.0 / UDC、Wi-Fi 5 (`rtw88`) / BT、TF 卡、I2C/SPI/CAN/GPIO |
| 温度与风扇 | 树外开源 `opiai_hwmon.ko` | 内置 **`hi1910b_hwmon`**（5 路温度 + 自动 PWM 曲线） |
| MIPI CSI-2 / JPEGD / VPC | 原厂支持 | 未实现（USB UVC 摄像头开箱即用） |

更详细的说明与已知边界请看：
- [docs/vendor-5.10.md](docs/vendor-5.10.md) — 原厂 5.10 NPU 模式、`opiai-npu` 切换与已知误报
- [docs/mainline-7.3.md](docs/mainline-7.3.md) — 主线 7.3 硬件矩阵、固件/桌面配置、播放器说明与双槽安全

## 前提条件

- 仅适配 **7.3 Linux 固件**（不适配 OpenHarmony 7.6 固件）。
- 宿主机已安装：`docker`、`sgdisk`（`gdisk`）、`debugfs`（`e2fsprogs`）、`xz`、`git`、`python3`。
- 从 Orange Pi 官方网盘下载 `20250922` 版 Ubuntu 22.04 镜像（推荐体积更小的 `minimal` 版）：
  - 官方网盘：https://pan.baidu.com/s/1lq4cRpjmN_zWIjsY3JgXcg?pwd=2y6m

## 构建步骤

```bash
# 1) vendor-5.10 + Ubuntu 24.04.5 LTS（默认）
./build.sh /path/to/opiaipro_20t_ubuntu22.04_minimal_aarch64_20250922.img.xz --mirror ustc --compress

# 2) vendor-5.10 + Ubuntu 26.04.1 LTS（启用纯 cgroup v2，适配 CANN 9.2.5）
./build.sh --kernel vendor-5.10 --release 26.04 --mirror ustc --compress

# 3) mainline-7.3 + Ubuntu 26.04.1 LTS（零闭源驱动；自动拉取 Youwenqwq/linux-hi1910b）
./build.sh --kernel mainline-7.3 --release 26.04 --mirror ustc --compress
```

首次运行会将 `boot_head.bin`（及 `vendor-5.10` 资产）缓存在 `vendor/`，后续构建可省略官方镜像路径。`mainline-7.3` 也支持 `--kernel-src /path/to/linux-hi1910b` 指定本地内核树。

## 烧录与首次登录

1. 写入 TF 卡或 NVMe SSD（将 `/dev/sdX` 替换为目标设备）：
   ```bash
   xzcat out/opiaipro_20t_ubuntu26.04_linux7.3_arm64.img.xz | sudo dd of=/dev/sdX bs=4M status=progress conv=fsync
   ```
2. 上电开机，首次启动会自动扩容根分区并生成独立 SSH 主机密钥。
3. 使用 `ssh ubuntu@<板子IP>` 登录（初始密码 `ubuntu`，首次登录强制改密）。

> 提示：`mainline-7.3` 打包镜像时只写入 NVMe/TF 主槽（`0x01000000` / `0x03800000`），备槽（`0x09000000` / `0x0B800000`）原厂 5.10 内核保持不动。

## 目录结构

```text
.
├── build.sh                          # 统一构建入口（--kernel vendor-5.10|mainline-7.3 --release 24.04|26.04）
├── profiles/
│   ├── vendor-5.10/                  # 原厂 5.10 + Ascend NPU（opiai_hwmon 模块 + 专属 overlay）
│   └── mainline-7.3/                 # 主线 Linux 7.3（build_kernel.sh、pack_image.py、ALSA UCM2、libva 补丁）
├── rootfs-overlay/                   # 双内核共享配置（fstab、通配 netplan、ssh-keygen、自动扩容）
├── scripts/                          # 公共提取、容器 rootfs 构建与镜像拼装脚本
└── docs/
    ├── vendor-5.10.md                # 5.10 NPU 模式说明
    └── mainline-7.3.md               # 7.3 主线矩阵、桌面与媒体指南
```

## License

- 构建脚本与配置采用 MIT License。
- `profiles/vendor-5.10/opiai_hwmon/` 采用 **GPL-2.0**；主线内核树详见 [linux-hi1910b](https://github.com/Youwenqwq/linux-hi1910b)（GPL-2.0）。
- 从官方镜像提取的华为昇腾资产与 `boot_head.bin` 归其原版权方所有，不随本仓库分发。
