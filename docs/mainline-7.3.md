# `mainline-7.3` 镜像指南

`mainline-7.3` 从 [linux-hi1910b](https://github.com/Youwenqwq/linux-hi1910b) 的[固定提交](../profiles/mainline-7.3/kernel.rev)构建内核与 DTB。打包器和用户态资源随本仓库提供。rootfs 不含华为闭源内核模块。

板上 `/usr/share/hi1910b/` 的 `image.rev` 和 `kernel.rev` 分别记录构建镜像时本仓库和内核仓库的提交；`kernel.sha256` 记录原始内核、DTB 和版本文件的校验和。手动升级主槽后，以 `uname -r` 末尾的 12 位提交号为准。

## 硬件支持矩阵

下表记录历次实机验证结果。设备编号按探测顺序分配，用 `v4l2-ctl --list-devices` 查找编解码池，用 `ls -l /dev/dri/by-path/` 区分显示控制器与 GPU。

| 子系统 | 状态 | 说明 |
|---|---|---|
| CPU / SMP / KVM | 已验证 | 4 核 EL2 启动、`/dev/kvm`、PMUv3（13 计数器） |
| 内存 / CMA | 已验证 | 24 GiB LPDDR4X。默认 CMA 池 256 MiB，设备树另有 512 MiB 可复用 HMI 池，合计 `CmaTotal: 786432 kB`。编解码缓冲区经 `dvpp0_smmu0` 映射。 |
| IOMMU / 中断 | 已验证 | GICv3 + ITS + `io_smmu` + `dvpp0_smmu0`（PASID 1）+ MBIGEN-v2 |
| 存储 / 网络 | 已验证 | PCIe NVMe、双 2.5GbE RTL8125B（`r8169`）、microSD（`sdhci_zodiac`） |
| USB / 无线 | 已验证 | USB 3.0 4 口 Hub、USB Gadget UDC、RTL8821CU Wi-Fi 5 & BT 4.2 |
| 低速总线 | 已验证 | 默认启用 6 路 I²C（`/dev/i2c-3`、`/dev/i2c-5` 至 `9`）、SPI0、CAN (`m_can`)、GPIO、UART0/2/7、看门狗 |
| 温控与风扇 | 已验证 | 内置 `hi1910b_hwmon`（5 路温度 + 自动 PWM；实板无测速脉冲线） |
| GPU (3D) | 已验证 | ARM Mali-G52 MC1，主线 `panfrost`（Mesa OpenGL ES 3.1）。板级电源域保持开启，未验证断电和动态调频 |
| 双路 HDMI | 已验证 | HDMI0 4K60 / 1080p120 + HDMI1 1080p60、`G2` 硬件光标、10-bit Deep Color、CRTC CTM |
| 视频硬解 (VDEC) | 已验证 | 4 核 V4L2 Stateless 池，H.264 / HEVC 8-bit `NV12`、HEVC Main10 `P010`（4K10 42 FPS，零 CMA，57/57 合规） |
| 视频硬编 (VENC) | 已验证 | 3 核 V4L2 Stateful 池，H.264 / HEVC Main（1080p 22–25 FPS，零 CMA，48/48 合规） |
| 音频 | 已验证 | RemixV100 3.5mm + HDMI0 LPCM（`card 0: hi1910b`，0 XRUN，ALSA UCM2 切换） |
| USB-C PD | 已识别，禁用协商 | `i2c-hisi` 可识别 FUSB302 (`0x22`)。请保持禁用，TCPM Hard Reset 可能导致整板掉电 |
| MIPI CSI-2 / VPC / JPEGD | 未实现 | USB UVC 摄像头可直接经 USB 3.0 使用 |
| DaVinci NPU | 试验性支持（`mainline-7.3-npu`） | 标准 `mainline-7.3` 不包含 NPU 驱动；需要主线 NPU 可选用试验性 `--kernel mainline-7.3-npu`（详见下文），需要完整 CANN 9.2.5 生态请使用 [`vendor-5.10` 镜像](vendor-5.10.md) |

## 桌面与媒体配套

镜像构建时已自动安装 ALSA UCM2 配置到 `/usr/share/alsa/ucm2/conf.d/hi1910b/`。如需在 Ubuntu 26.04 上使用完整桌面与硬件视频加速：

1. **固件文件**（来自上游 `linux-firmware`）：
   - 双 2.5GbE：`/lib/firmware/rtl_nic/rtl8125b-2.fw`
   - Wi-Fi 5：`/lib/firmware/rtw88/rtw8821c_fw.bin`
   - 蓝牙 4.2：`/lib/firmware/rtl_bt/rtl8821c_fw.bin`、`rtl8821c_config.bin`
2. **Mesa `kmsro` 软链**（零拷贝 GPU -> VDP 显示）：
   ```bash
   sudo ln -sf libdril_dri.so /usr/lib/aarch64-linux-gnu/dri/hi1910b-vdp_dri.so
   ```
3. **VA-API 补丁**：[libva-v4l2-request-m2m-enc](../profiles/mainline-7.3/userspace/libva-v4l2-request-m2m-enc/) 提供 H.264 编码桥接与预导出缓冲池修复补丁。
4. **桌面播放**：建议在 Wayland 下使用 `mpv` 的 `vo=dmabuf-wayland` 输出。镜像不预装桌面和播放器。

## 板上回归

音视频空闲且使用默认耳机路由时，运行 `sudo hi1910b-smoke --compliance`（静音播放、丢弃录音）。接入显示器时加 `--display`；`--fan` 会短暂切换到满速后恢复自动温控。

如需并发测试，先在板上安装依赖，再从本仓库根目录运行：

```bash
sudo apt install ffmpeg v4l-utils gstreamer1.0-tools gstreamer1.0-plugins-base gstreamer1.0-plugins-bad
./tests/media-regression.sh
```

脚本将四路 H.264 多切片、HEVC Main/Main10 解码结果与 FFmpeg 软解逐字节比较，同时检查三路编码输出的格式、帧数和可解码性。

## 已知硬件与软件边界

- **HDMI0 视频叠加层**：直接把 VDEC 输出交给 `kmssink` 的 V0 图层播放 4K30 `NV12` 时，实测出现下半屏发绿和大量丢帧。硬解结果正确不代表显示正常；`media-regression.sh` 不检查 HDMI 画面。
- **4K 播放与单核 Mali-G52 带宽**：
  - Chromium 硬解可稳跑 **4K60**（0 报错、0 字节 CMA）。
  - `mpv` 使用 `vo=dmabuf-wayland` 播放 4K30 8-bit SDR（`NV12`）可 0 掉帧；但 `mpv 0.41` 的 OSC 控制栏会触发 GNOME 50 Mutter 的 `wl_buffer.release` 滞后，如需保留控制条避免冻结可配置 `wayland-present=no`（或设为 `osc=no`）。
  - 4K30 10-bit HDR（`P010`，24 MiB/帧线性）在全屏 1080p 渲染下受单核 Mali-G52 带宽限制，极限约 17–20 FPS（窗口化可达满帧）；VDP `V0` 硬件图层仅支持 8-bit `NV12`。
- **RTL8821CU USB 并发初始化竞态**：`btusb` 与 `rtw88_8821cu` 共享同一颗 USB 2.0 组合芯片（`hiusbc2`），冷启并发访问时偶现 `write register 0x5 failed with -71`（`EPROTO`），极少数情况下会导致 `usb 3-1` 挂死；重启后 Wi-Fi（2.4/5 GHz）与蓝牙扫描均恢复正常。
- **无线规则库**：内置 cfg80211 第一次请求 `regulatory.db` 时根分区还没挂载。`opiai-regdb.service` 在网络启动前重新加载发行版签名数据库，不指定国家代码。可用 `systemctl status opiai-regdb` 和 `iw reg get` 检查。
- **从旧内核升级**：若旧内核在 GL3523 休眠时直接关机，热重启后可能只出现 `05e3:0610`（USB 2.0）。首次升级后用 `lsusb -d 05e3:0620` 确认 SuperSpeed 集线器在线；缺失时断电重上电一次（新内核关机前会自动唤醒集线器）。
- **启动槽与根分区**：`assemble_img.sh` 只替换模板主槽（`0x01000000` / `0x03800000`）并校验备槽（`0x09000000` / `0x0B800000`）未变。切换启动槽只更换内核与 DTB，不切换根分区，也不会恢复 NPU 用户空间。

## 试验性主线 NPU 配置（`mainline-7.3-npu`）

`mainline-7.3-npu` 是基于 [linux-hi1910b](https://github.com/Youwenqwq/linux-hi1910b) `hi1910b-7.3-npu` 分支的**试验性**构建配置，保留 `mainline-7.3` 的全部桌面、编解码与虚拟化能力，并额外集成：

- **开源内核驱动**：`hi1910b_npu_ts.ko`（多队列 STARS 调度、SMMUv3 PASID 进程隔离、AI Core 故障温恢复、只读 `busy_ns` / `queues` sysfs 遥测）。
- **非 root 权限**：内置 `99-hi1910b-npu.rules`（`/dev/hi1910b-npu` 为 `0660 root:npu`），`ubuntu` 用户默认加入 `npu` 组。
- **用户态工具（源码构建）**：零外部依赖的 Rust 工具 `/usr/local/bin/hi1910b-npu`（设备查询、`.om` 解析与执行、复位）及软链 `/usr/local/bin/npu-smi`（支持 `npu-smi`、`npu-smi info --detail`、`-w` 实时刷新、`--json`、`--health`，全程非 root 可读）。

### 固件说明与使用

- NPU 启动需要原厂 TS 固件 `tsch_fw.bin`（`/lib/firmware/hi1910b/tsch_fw.bin`），本仓库不随代码分发该闭源固件。
- 若本地构建目录存在已提取的 `vendor/ascend-310b1-25.2.0.tar.gz`，构建脚本会自动提取 `tsch_fw.bin`；否则镜像仍可正常构建启动，`hi1910b-npu-ts.service` 在缺少固件时会自动跳过，后续手动放入 `/lib/firmware/hi1910b/tsch_fw.bin` 并执行 `sudo systemctl start hi1910b-npu-ts` 即可。
- 单独编译 `mainline-7.3-npu` 内核、DTB 与模块包：
  ```bash
  ./profiles/mainline-7.3/build_kernel.sh --profile mainline-7.3-npu
  ```
- 注意：该配置处于试验阶段，不兼容华为闭源 CANN 运行时，目前面向 `.om` 模型直跑、自研 AI Core 算子与开源驱动开发。

## 单独构建内核与打包

仅更新现有系统内核（不重打整盘 rootfs）时：

```bash
# 仅编译，无需固件。产物为 out/Image-7.3 和 out/hi1910b-orangepi-aipro-20t.dtb。
./profiles/mainline-7.3/build_kernel.sh
(cd out && sha256sum -c kernel.sha256)

# 已提取官方模板时，加 --template 同时生成两个主槽文件。
./profiles/mainline-7.3/build_kernel.sh --template vendor/boot_head.bin
ls out/uimage-7.3.bin out/dtimg-7.3.bin
```

**内核与 DTB 必须成对更新。** 这两个 `.bin` 文件不是整盘镜像。使用 `kexec_file_load` 时，目标内核继承运行中的设备树，仅替换 `/boot/Image` 不会更新 DT。

`build.sh` 和 `build_kernel.sh` 均可用 `--kernel-src DIR` 指定干净的本地内核仓库，或用 `--kernel-ref REF` 获取其他提交、分支或标签。同时指定时，本地 `HEAD` 必须与 `REF` 一致。可用 `LINUX_HI1910B_REPO` 指向 Git 镜像。构建完整镜像时，组装脚本会核对当前工作树、内核产物和根分区内的版本与校验和。
