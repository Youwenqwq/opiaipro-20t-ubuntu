# `mainline-7.3` Profile Guide (Linux 7.3 LTS)

`mainline-7.3` 使用 [Youwenqwq/linux-hi1910b](https://github.com/Youwenqwq/linux-hi1910b) 的 `hi1910b-7.3` 分支，在 root filesystem 中不含任何华为闭源驱动或模块，面向日常 ARM64 Linux 桌面、硬件编解码与 KVM 虚拟化场景。

## 硬件支持矩阵

| 子系统 | 状态 | 说明 |
|---|---|---|
| CPU / SMP / KVM | 已验证 | 4 核 EL2 启动、`/dev/kvm`、PMUv3（13 计数器） |
| 内存 / CMA | 已验证 | 24 GiB LPDDR4X，精简 **256 MiB CMA**（DVPP 走 `dvpp0_smmu0` 零 CMA） |
| IOMMU / 中断 | 已验证 | GICv3 + ITS + `io_smmu` + `dvpp0_smmu0`（PASID 1）+ MBIGEN-v2 |
| 存储 / 网络 | 已验证 | PCIe NVMe、双 2.5GbE RTL8125B（`r8169`）、microSD（`sdhci_zodiac`） |
| USB / 无线 | 已验证 | USB 3.0 4 口 Hub、USB Gadget UDC、RTL8821CU Wi-Fi 5 & BT 4.2 |
| 低速总线 | 已验证 | 7x I2C、SPI0、CAN (`m_can`)、GPIO、UART0/2/7、看门狗 |
| 温控与风扇 | 已验证 | 内置 `hi1910b_hwmon`（5 路温度 + 自动 PWM；实板无测速脉冲线） |
| GPU (3D) | 已验证 | ARM Mali-G52 MC1，主线 `panfrost`（Mesa OpenGL ES 3.1） |
| 双路 HDMI | 已验证 | HDMI0 4K60 / 1080p120 + HDMI1 1080p60、`G2` 硬件光标、10-bit Deep Color、CRTC CTM |
| 视频硬解 (VDEC) | 已验证 | 4 核 V4L2 Stateless 池，H.264 / HEVC 8-bit `NV12` & 10-bit `P010`（4K10 42 FPS，零 CMA，57/57 合规） |
| 视频硬编 (VENC) | 已验证 | 3 核 V4L2 Stateful 池，H.264 / HEVC Main（1080p 22–25 FPS，零 CMA，48/48 合规） |
| 音频 | 已验证 | RemixV100 3.5mm + HDMI0 LPCM（`card 0: hi1910b`，0 XRUN，ALSA UCM2 切换） |
| USB-C PD | 可选 | `i2c-hisi` 可识别 FUSB302 (`0x22`)，默认保持禁用防 TCPM Hard Reset 掉电 |
| MIPI CSI-2 / VPC / JPEGD | 未实现 | USB UVC 摄像头可直接经 USB 3.0 使用 |
| DaVinci NPU | 不在范围 | 依赖闭源 5.10 模块，建议保留在 NVMe 备槽按需切换 |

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
3. **VA-API 补丁**：`profiles/mainline-7.3/userspace/libva-v4l2-request-m2m-enc/` 提供针对 `libva-v4l2_request` 的 H.264 编码桥接与预导出缓冲池修复补丁。

## 已知硬件与软件边界

- **4K 播放与单核 Mali-G52 带宽**：
  - Chromium 硬解可稳跑 **4K60**（0 报错、0 字节 CMA）。
  - `mpv` 使用 `vo=dmabuf-wayland` 播放 4K30 8-bit SDR（`NV12`）可 0 掉帧；但 `mpv 0.41` 的 OSC 控制栏会触发 GNOME 50 Mutter 的 `wl_buffer.release` 滞后，如需保留控制条避免冻结可配置 `wayland-present=no`（或设为 `osc=no`）。
  - 4K30 10-bit HDR（`P010`，24 MiB/帧线性）在全屏 1080p 渲染下受单核 Mali-G52 带宽限制，极限约 17–20 FPS（窗口化可达满帧）；VDP `V0` 硬件图层仅支持 8-bit `NV12`。
- **RTL8821CU USB 并发初始化竞态**：`btusb` 与 `rtw88_8821cu` 共享同一颗 USB 2.0 组合芯片（`hiusbc2`），冷启并发访问时偶现 `write register 0x5 failed with -71`（`EPROTO`），极少数情况下会导致 `usb 3-1` 挂死；重启后 Wi-Fi（2.4/5 GHz）与蓝牙扫描均恢复正常。
- **双槽安全**：`assemble_img.sh` 在 `mainline-7.3` 模式下仅将 `Image-7.3` 与 DTB 打包写入主槽（`0x01000000` / `0x03800000`），不会修改备槽（`0x09000000` / `0x0B800000`）。

## 单独构建内核与打包

仅更新现有系统内核（不重打整盘 rootfs）时：

```bash
./profiles/mainline-7.3/build_kernel.sh
python3 ./profiles/mainline-7.3/pack_image.py pack-uimage \
    --template vendor/boot_head.bin --input out/Image-7.3 --output out/uimage-7.3.bin
python3 ./profiles/mainline-7.3/pack_image.py pack-dtimg \
    --template vendor/boot_head.bin --input out/hi1910b-orangepi-aipro-20t.dtb --output out/dtimg-7.3.bin
```
