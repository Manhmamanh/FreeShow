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
| Khách mời | Gọi khách từ xa qua link VDO.Ninja: hình + tiếng vào thẳng Mixer, dùng được PiP/FX/Key/ISO như camera |

## Thêm nguồn (7 tab)
Bấm **+ Thêm nguồn** (hoặc kéo-thả file vào cửa sổ):

| Tab | Có gì |
|---|---|
| 📷 Camera | Webcam, capture card, iPhone (Continuity Camera). Tự ghép micro cùng tên. |
| 🎤 Âm thanh | Micro / sound card, file nhạc MP3/WAV/M4A… |
| 📁 File | Video MP4/MOV/MKV (có tiếng, tự lặp), ảnh PNG/JPG |
| 📊 Thuyết trình | PowerPoint, Keynote, Word, Excel, CSV, PDF (từng trang) + **Website** |
| 👤 Khách mời | Link + **mã QR**, đổi tên, trạng thái, Copy link, PVW, kết nối lại, xoá |
| 📡 NDI / Màn hình | Cả màn hình, **một cửa sổ** (macOS), nguồn **NDI** trong LAN |
| ✨ Khác | Hình test, sọc màu, nền đen |

### Thuyết trình / tài liệu
- File Office được chuyển sang PDF bằng **LibreOffice** (miễn phí) → hoặc Keynote/Pages/Numbers → hoặc Microsoft Office nếu máy có. PDF mở thẳng. Lần đầu vài giây, lần sau mở ngay (bộ nhớ đệm).
- Đổi trang: nút ◀ ▶ trên ô, phím **← → / PgUp PgDn** (bút trình chiếu dùng được) — áp dụng cho tài liệu đang lên sóng, nếu không thì tài liệu ở Preview.
- Chuột phải ô → **Tự chuyển trang** mỗi 5–60 giây khi lên sóng; Trang đầu / Trang cuối.
- Excel/CSV: tự cắt lề trắng, phóng bảng cho rõ. Hiệu ứng động/video trong slide không giữ (mỗi trang là 1 ảnh).

### Website
- Cần Chrome / Edge / Brave / Chromium trên máy (chạy ngầm, không hiện cửa sổ).
- Nút ⟳ tải lại, ▲ ▼ cuộn; chuột phải → đổi địa chỉ (không phải mở lại trình duyệt).

### Một cửa sổ (macOS)
- Quay đúng 1 cửa sổ, cửa sổ khác che lên không sao. Cửa sổ đóng rồi mở lại vẫn tự tìm lại theo tên app + tiêu đề.
- Lần đầu macOS hỏi quyền **Ghi màn hình**: Cài đặt hệ thống → Quyền riêng tư & Bảo mật → Ghi màn hình → bật Haidangshow Mixer → mở lại app.
- Cửa sổ đang thu nhỏ (minimize) thì không quay được.

### NDI (thử nghiệm)
- Cần cài **NDI Tools** (miễn phí, ndi.video/tools); app tự nạp thư viện NDI, chưa cài thì hiện hướng dẫn.
- Nhận: tab NDI / Màn hình → **Tìm nguồn NDI** → + Thêm (hình + tiếng).
- Phát: Cài đặt → Xuất hình → **Phát Program qua NDI** (đặt tên nguồn) — máy khác trong LAN thấy Program + tiếng tổng.

## Khách mời (gọi từ xa)
1. **👤 Khách mời** (trên thanh tiêu đề) → nhập tên (tuỳ chọn) → **+ Thêm khách mời**.
2. Cho khách **quét mã QR** bằng camera điện thoại, hoặc **Copy link** gửi qua Zalo/Messenger. Khách mở bằng Chrome/Safari, cho phép camera + micro — **không cần cài gì**.
3. Thẻ khách hiện trạng thái: *Chờ khách mở link* → *Khách đang vào…* → **● LIVE**. Khách thoát/reload thì app tự chờ và nhận lại. Nút ⟳ để kết nối lại, PVW để đưa lên Preview.
4. Trên ô nguồn của khách: nút **QR** mở lại thẻ mời.

Ghi chú:
- Dùng máy chủ công cộng của VDO.Ninja (miễn phí, mã nguồn mở) để bắt tay; hình/tiếng đi thẳng giữa máy khách và Mixer (WebRTC), có mã hoá.
- Mạng 4G/công ty quá chặt có thể không kết nối được (chưa dùng máy chủ TURN). Khi đó cho khách dùng Wi-Fi khác.

## Xuất hình (Cài đặt → Xuất hình)
- **Nhận diện lại màn hình** sau khi cắm máy chiếu / màn hình phụ; **Hiện số trên từng màn hình** để biết màn hình nào là số mấy.
- Chọn **Màn hình N** → Program tự mở toàn màn hình trên đó (nút trên thanh tiêu đề đổi thành *Xuất: MH N*). Chọn *Cửa sổ thường* để tự kéo.
- Màn hình đã chọn bị rút ra: tự quay về cửa sổ thường và báo ⚠.
- Cỡ chữ giao diện: Nhỏ / Vừa / Lớn / Rất lớn. Cỡ ô nguồn: thanh trượt dưới cùng.

## Phím tắt (F1 hoặc nút ? để xem trong app)
| Phím | Việc |
|---|---|
| 1–9 | Chọn Preview |
| Shift+1–9 | Cắt thẳng lên Program |
| Space / Enter | AUTO (chuyển cảnh) |
| C | CUT |
| B | FTB (fade to black) |
| ← → / PgUp PgDn | Đổi trang tài liệu |
| Nhấp đúp ô | Lên sóng ngay |
| Chuột phải ô | Đổi tên, FX, PiP, tự chuyển trang, xoá… |

## Chưa có (giai đoạn sau)
- Máy chủ TURN cho khách ở mạng quá chặt.
- Replay.
- NDI và quay cửa sổ chưa thử trên máy thật (container build là Linux) — cần anh test và báo lỗi.

## Dev
```bash
cargo test --lib
cargo run --release
```
Thử khách mời không cần giao diện: `cargo run --release --example guest_probe -- <stream_id>` (in trạng thái, số khung hình, mức tiếng; lưu ảnh khung hình).

Có thể chỉ định FFmpeg bằng biến môi trường `HAIDANGSHOW_FFMPEG=/đường/dẫn/ffmpeg`.
