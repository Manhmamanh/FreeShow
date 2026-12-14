# Haidangshow Mixer (bản Rust gốc)

Bàn trộn hình native viết bằng Rust: egui + wgpu (GPU Metal trên Mac) + FFmpeg. Mục tiêu là giao diện mượt, ít CPU và RAM hơn bản Electron.
Trình chiếu slide và lời bài hát vẫn dùng app Haidangshow cũ.

## Cài trên Mac
1. Tải `HaidangshowMixer-arm64.dmg` (Apple Silicon) hoặc `HaidangshowMixer-x64.dmg` (Intel) từ release `rust-mixer-latest`.
2. Kéo **Haidangshow Mixer** vào Applications, rồi chạy lệnh dưới đây trong Terminal:
   `xattr -cr "/Applications/Haidangshow Mixer.app"`
3. Lần đầu mở app sẽ hỏi quyền Camera, Micro và Ghi màn hình (System Settings → Privacy). Cấp quyền xong thì mở lại app.

## Tính năng v1
| Nhóm | Có gì |
|---|---|
| Lõi Mixer | Nguồn: camera, màn hình, file video/ảnh, test pattern. Có Preview/Program, CUT, AUTO, T-bar, FTB. Hiệu ứng chuyển cảnh: Fade, Wipe, Slide, Push, Zoom |
| Âm thanh | Mỗi nguồn có fader, nút Mute, AFV (âm theo hình), meter; có Master; camera tự gắn micro |
| REC | Ghi Program ra MP4 H.264 (VideoToolbox) + AAC 192k, CFR, không bị cắt ngắn |
| ISO | Ghi riêng từng camera, kèm micro đã gắn với camera đó |
| PiP | 4 ô PiP: vị trí, kích thước, viền, bo góc |
| FX/Key | Chroma key, sáng/tương phản/bão hòa/gamma/hue/nhiệt màu, LUT `.cube` |
| Màn hình chiếu | Cửa sổ Program riêng; nhấn F hoặc double-click để toàn màn hình |

## Phím tắt
| Phím | Việc |
|---|---|
| 1–9 | Chọn Preview |
| Shift+1–9 | Cắt thẳng lên Program |
| Space / Enter | AUTO (chuyển cảnh) |
| C | CUT |
| B | FTB (fade to black) |

## Chưa có (giai đoạn sau)
- Khách mời qua VDO.Ninja / WebRTC.
- Replay.

## Dev
```bash
cargo test --lib
cargo run --release
```
Có thể chỉ định FFmpeg bằng biến môi trường `HAIDANGSHOW_FFMPEG=/đường/dẫn/ffmpeg`.
