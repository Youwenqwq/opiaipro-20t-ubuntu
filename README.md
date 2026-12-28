# Orange Pi AI Pro 20T — Ubuntu Image Builder

为 **Orange Pi AI Pro 20T（Hi1910B / Ascend 310B1）** 构建 **Ubuntu 24.04.5 LTS** / **Ubuntu 26.04.1 LTS** 系统镜像，支持三条内核配置：

- **`vendor-5.10`（默认）**：保留原厂 Linux `5.10.0+` 内核与 Ascend 310B1 25.2.0 驱动栈，完整支持 NPU 与 CANN 9.2.5。
- **`mainline-7.3`**：基于 [linux-hi1910b](https://github.com/Youwenqwq/linux-hi1910b) 的 Linux 7.3 板级移植，根文件系统不含华为闭源驱动或内核模块，适合桌面、硬件编解码与虚拟化。
- **`mainline-7.3-npu`（试验性）**：基于 `linux-hi1910b` 的 `hi1910b-7.3-npu` 分支，在主线 7.3 基础上集成开源 NPU TS/STARS 驱动（`hi1910b_npu_ts.ko`）、非 root `npu` 设备权限以及零依赖 Rust 工具 `hi1910b-npu` / `npu-smi`（`.om` 执行与实时硬件监控）。运行 NPU 仍需用户提供原厂 `tsch_fw.bin` 固件。

本仓库本身不包含任何华为闭源二进制文件或预编译内核模块；`boot_head.bin`（及 `vendor-5.10` 所需的 NPU 驱动包）在构建时从你本地提供的官方 `20250922` 镜像提取。

## 路线对比与主线 7.3 简明功能矩阵

| 维度 / 硬件能力 | `vendor-5.10`（NPU） | `mainline-7.3`（主线） |
|---|---|---|
| 内核版本 | 原厂 `5.10.0+` | Linux `7.3.11` + Hi1910B 板级补丁 |
| rootfs 闭源驱动 | 含 Ascend 310B1 25.2.0 驱动 | **零华为闭源驱动** |
| CPU / 虚拟化 | 4 核（NPU 模式保留 1 核给 AICPU） | 4 核 EL2 + **KVM** (`/dev/kvm`) + PMUv3 |
| 内存 / CMA | 24 GiB 统一内存 + Hugepages | 24 GiB；CMA 默认池 256 MiB，另有 512 MiB 可复用 HMI 池 |
| **DaVinci NPU / CANN** | **支持**（`npu-smi`、CANN 9.2.5） | 不支持（试验性支持见 `mainline-7.3-npu`） |
| GPU (ARM Mali-G52) | 闭源方案 | 主线 **`panfrost`**（Mesa OpenGL ES 3.1） |
| HDMI 显示 | 基础输出 | **双屏原生 HDMI**（HDMI0 4K60 / 1080p120 + HDMI1 1080p60）、`G2` 硬件光标、10-bit Deep Color |
| 硬件视频解码 (VDEC) | 闭源 DVPP | **4 核 V4L2 Stateless 池**（H.264 / HEVC 8-bit `NV12`、HEVC Main10 `P010`，零 CMA，57/57 合规） |
| 硬件视频编码 (VENC) | 闭源 DVPP | **3 核 V4L2 Stateful 池**（H.264 / HEVC Main，零 CMA，48/48 合规） |
| 音频（3.5mm / HDMI0） | 原厂驱动 | 主线 ASoC `hi1910b` + ALSA UCM2 切换（0 XRUN） |
| 网络 / USB / SD / 低速总线 | 支持 | NVMe、双 2.5GbE (`r8169`)、USB 3.0 / UDC、Wi-Fi 5 (`rtw88`) / BT、TF 卡、I2C/SPI/CAN/GPIO |
| 温度与风扇 | 树外开源 `opiai_hwmon.ko` | 内置 **`hi1910b_hwmon`**（5 路温度 + 自动 PWM 曲线） |
| MIPI CSI-2 / JPEGD / VPC | 原厂支持 | 未实现（USB UVC 摄像头开箱即用） |

更详细的说明与已知边界请看：
- [docs/vendor-5.10.md](docs/vendor-5.10.md) — 原厂 5.10 NPU 模式、`opiai-npu` 切换与已知误报
- [docs/mainline-7.3.md](docs/mainline-7.3.md) — 主线 7.3 硬件矩阵、固件与桌面配置、板上回归与双槽安全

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

# 3) mainline-7.3 + Ubuntu 26.04.1 LTS（首次构建也可直接运行这条命令）
./build.sh /path/to/opiaipro_20t_ubuntu22.04_minimal_aarch64_20250922.img.xz \
    --kernel mainline-7.3 --release 26.04 --mirror ustc --compress

# 4) mainline-7.3-npu（试验性，含开源 NPU 驱动与 npu-smi）+ Ubuntu 26.04.1 LTS
./build.sh --kernel mainline-7.3-npu --release 26.04 --mirror ustc --compress
```

首次运行会将 `boot_head.bin`（及 `vendor-5.10` 资产）缓存在 `vendor/`，后续构建可省略官方镜像路径。

`mainline-7.3` 通过 [kernel.rev](profiles/mainline-7.3/kernel.rev) 固定 [linux-hi1910b](https://github.com/Youwenqwq/linux-hi1910b) 提交。构建完整镜像请使用干净的 Git 工作树。脚本优先复用同级、同版本的内核仓库，否则自动拉取。只编译内核和 DTB [无需官方镜像](docs/mainline-7.3.md#单独构建内核与打包)。`vendor-5.10` 不依赖主线内核仓库。

## 烧录与首次登录

1. 写入 TF 卡或 NVMe SSD（将 `/dev/sdX` 替换为目标设备）：
   ```bash
   xzcat out/opiaipro_20t_ubuntu26.04_linux7.3_arm64.img.xz | sudo dd of=/dev/sdX bs=4M status=progress conv=fsync
   ```
2. 上电开机。首次启动会自动扩容根分区，并在板上生成 `machine-id` 和 SSH 主机密钥。重刷后请通过串口核对新的 SSH 指纹（`ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub`）。
3. 使用 `ssh ubuntu@<板子IP>` 登录（初始密码 `ubuntu`，首次登录强制改密）。

> **整盘烧录会覆盖目标盘的分区、主槽和备槽。** `mainline-7.3` 镜像仅替换官方模板的主槽，备槽沿用模板内容。只升级主槽请看[单独构建内核与打包](docs/mainline-7.3.md#单独构建内核与打包)。

## 目录结构

```text
.
├── build.sh                          # 统一构建入口（--kernel vendor-5.10|mainline-7.3|mainline-7.3-npu --release 24.04|26.04）
├── profiles/
│   ├── vendor-5.10/                  # 原厂 5.10 + Ascend NPU（opiai_hwmon 模块 + 专属 overlay）
│   ├── mainline-7.3/                 # 固定内核版本、启动槽打包器、用户态资源与 overlay
│   └── mainline-7.3-npu/             # 试验性主线 NPU 配置（kernel.rev、hi1910b-npu/npu-smi 源码、udev 与服务）
├── docker/kernel/                    # ARM64 交叉编译环境
├── tests/                            # 板上硬件自检与并发编解码回归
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
