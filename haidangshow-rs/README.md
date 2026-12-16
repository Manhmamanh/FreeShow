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
| Âm thanh | Mỗi nguồn có fader thật (rãnh, vạch dB, nhấp đúp = 0 dB, lăn chuột chỉnh), đồng hồ LED có giữ đỉnh, Mute, AFV (âm theo hình), trạng thái ON AIR; Master stereo + báo QUÁ TẢI; camera tự gắn micro |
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
- **Excel / CSV / ODS**: app tự vẽ bảng (không cần Office): mỗi sheet một trang, tiêu đề cột lặp lại, số định dạng kiểu Việt Nam (1.234.567; 12,5), bảng rộng tự chia nhóm cột. Hiệu ứng động/video trong slide không giữ (mỗi trang là 1 ảnh).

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

## Nhóm nguồn
Ô nguồn chia theo nhóm: 📷 Camera & màn hình · 📊 Trình chiếu · 🎬 Video & ảnh · 👤 Khách mời · 🎤 Âm thanh.
- Chip lọc phía trên: bấm 1 nhóm để chỉ xem nhóm đó; bấm tên nhóm để thu gọn (còn 1 dòng nút).
- Mọi ô cao bằng nhau: ◀ ▶ (trang), ⟳ ▲ ▼ (web), 🔁 Lặp nằm đè trên hình. Số 1–9 vẫn theo thứ tự thêm nguồn.
- **▦ Theo nhóm / ▭ 1 hàng**: chế độ 1 hàng xếp mọi nguồn trên một dải ngang (cuộn ngang), ô to theo chiều cao còn trống. Chip lọc nhóm vẫn dùng được.

## Camera
- Lần đầu dùng, macOS hỏi quyền Camera → bấm **OK**. Nếu đã lỡ từ chối: ô camera hiện nút **🔓 Mở quyền Camera** → bật Haidangshow Mixer.
- App tự dò chế độ camera hỗ trợ (cỡ hình + số khung/giây) khi chế độ mặc định bị từ chối, nên không còn lỗi `Input/output error`.
- Camera đang bị app khác dùng (Zoom, FaceTime, Teams…) hoặc bị rút ra: ô báo lý do và **tự kết nối lại** khi camera rảnh / cắm lại.

## Thanh điều khiển dưới khung Program
| Nút | Việc |
|---|---|
| ◀ ▶ | Đổi trang tài liệu đang lên sóng |
| ⏵ | Tự chuyển trang (10 giây/trang) |
| 🔓 / 🔒 | **Khoá Program**: chặn CUT/AUTO/FTB/T-bar và phím tắt để không lỡ tay |
| FADE ▾ | Kiểu + thời gian chuyển cảnh |
| ✨ | Mở bảng **Lớp phủ** |
| ✏ | **Công cụ trình chiếu** |
| ⚙ | Cài đặt xuất hình |
| ⏏ | **Xuất Program ra màn hình ngoài / máy chiếu**; ▼ để chọn màn hình, hiện số màn hình, NDI |

## Cột chuyển cảnh (giữa Preview và Program)
Nút to, giãn theo chiều cao màn hình: **CUT**, **AUTO** (đỏ khi đang chuyển), 5 kiểu chuyển cảnh (2 nút/hàng), thời gian nhanh 0.3 / 0.5 / 1 / 2 giây + thanh kéo ms, **FTB**, **T-BAR** dạng tay gạt rộng (kéo trái/phải), 4 nút PiP.

## Công cụ trình chiếu (✏)
Vẽ / trỏ thẳng trên khung PROGRAM hoặc trên màn hình chiếu — khán giả, bản ghi và NDI đều thấy.
| Công cụ | Phím | Việc |
|---|---|---|
| 🖱 Con trỏ | P | Hiện mũi tên chuột to lên màn chiếu |
| 🔴 Laser | L | Chấm laser đỏ có vệt mờ |
| 🔦 Tiêu điểm | S | Làm tối xung quanh, sáng vùng quanh chuột; lăn chuột đổi cỡ |
| 🔍 Zoom | Z | Lăn chuột phóng to (tới 6×) quanh con trỏ, kéo để di chuyển, nhấp đúp về 100% |
| ✏ Bút · 🖊 Dạ quang · ✒ Phấn | D · H · K | Vẽ; 8 màu, chỉnh độ dày |
| ⌫ Tẩy | E | Xoá nét chạm vào |
Thêm: **Bảng đen / Bảng trắng** che Program để giảng bài, ⟲ hoàn tác (Ctrl/⌘+Z), 🗑 xoá nét, Esc tắt công cụ. Phím công cụ chỉ chạy khi thanh ✏ đang mở.

## Lớp phủ (✨ ở chân trang hoặc dưới Program)
Đè lên Program, máy chiếu, bản ghi và NDI. Mỗi thẻ có công tắc Hiện/Ẩn.
| Thẻ | Có gì |
|---|---|
| 🏆 Tỷ số | **Tên giải**, tên + màu 2 đội, **logo 2 đội + logo giải**, +/− điểm, hiệp/set, đổi bên; **đồng hồ trận** riêng (đếm lên/đếm ngược, hiệp 45/20/12/10 phút, bù giờ "+3"); 2 kiểu bảng: **1 thanh** (trên giữa) hoặc **2 dòng** (góc màn hình) |
| 👤 Tên khách | Họ tên + chức danh, trượt vào; màu riêng cho dòng chức danh |
| 🕒 Giờ · Ngày · Âm lịch | Giờ (có/không giây), thứ + ngày dương, **âm lịch Việt Nam** (can chi, tháng nhuận), vị trí, **thời tiết** (Open-Meteo, miễn phí, tự cập nhật 15 phút) |
| ⏱ Đồng hồ | Đếm ngược (1–30 phút hoặc mm:ss) / bấm giờ; đỏ khi sắp hết, nhấp nháy HẾT GIỜ; "Số thật to" |
| 📰 Chữ chạy | Nhãn + nội dung, tốc độ, chạy ở **chân** hoặc **đỉnh** màn hình |
| 🖼 Logo | PNG trong suốt, 9 vị trí + lệch %, cỡ %, độ đậm |
| 📱 Điều khiển từ xa | Xem mục dưới |

**🎨 Kiểu** (mở trong từng thẻ): font, cỡ (40–250%), màu chữ / nền / nhấn, độ đậm nền (0 = chỉ chữ, có bóng chữ), bo góc, đổ bóng, **9 vị trí** + lệch ngang/dọc theo %.
- Font có sẵn, đủ dấu tiếng Việt: Be Vietnam Pro, Inter, Roboto Condensed (thể thao), Oswald (tiêu đề), Montserrat, Noto Serif; hoặc **Font từ file** .ttf/.otf.
- **🎨 Mẫu nhanh**: F88 (xanh #003A70 · cam #F37021), Thể thao, Bản tin, Tối giản, Sang trọng — áp cho mọi lớp phủ một lần.
- Lớp phủ chỉ vẽ lại khi có thay đổi (đồng hồ: 1 lần/giây); phần tĩnh được giữ sẵn nên chữ chạy chỉ tốn ~2 ms/khung 1080p.

## Điều khiển từ xa (điện thoại, Companion, Stream Deck, app tỷ số…)
Lớp phủ → 📱 Điều khiển từ xa → bật. Quét **mã QR** bằng điện thoại cùng Wi-Fi/LAN → trang điều khiển: CUT/AUTO/FTB, chọn nguồn, đổi trang, tỷ số, đồng hồ, tên khách, chữ chạy, bật/tắt lớp phủ, laser/tiêu điểm.

API cho phần mềm khác (GET, mọi lệnh cần `k=` mã truy cập hiện trong app; nút *Copy API mẫu*):
```
http://IP:8090/api/state?k=MA                                  trạng thái (JSON)
http://IP:8090/api/cmd?k=MA&action=score&team=a&delta=1        +1 điểm đội A (team=b, delta=-1, set=3)
http://IP:8090/api/cmd?k=MA&action=score_reset
http://IP:8090/api/cmd?k=MA&action=show&item=score&on=toggle   item: logo|info|timer|score|lower|ticker|all; on: 1|0|toggle
http://IP:8090/api/cmd?k=MA&action=lower&name=Nguyễn%20Văn%20A&title=Giám%20đốc
http://IP:8090/api/cmd?k=MA&action=set&key=ticker.text&value=...  key: lower.name|lower.title|ticker.text|ticker.label|score.team_a|score.team_b|score.period|score.league|score.added|score.a|score.b|info.place|timer.label|timer.duration
http://IP:8090/api/cmd?k=MA&action=timer&op=toggle             op: start|pause|toggle|reset
http://IP:8090/api/cmd?k=MA&action=match&op=toggle             đồng hồ trận; op: start|pause|toggle|reset
http://IP:8090/api/cmd?k=MA&action=theme&name=sport            name: f88|sport|news|minimal|luxury
http://IP:8090/api/cmd?k=MA&action=cut      (auto, ftb)
http://IP:8090/api/cmd?k=MA&action=preview&n=2                 (program&n=2 = cắt thẳng)
http://IP:8090/api/cmd?k=MA&action=page&delta=1
http://IP:8090/api/cmd?k=MA&action=ink&tool=laser              tool: off|pointer|laser|spotlight|zoom|pen|highlighter|chalk|eraser; op=clear|undo
```
Bitfocus Companion: module *Generic HTTP* → GET URL ở trên. Đổi mã truy cập thì link cũ hết hiệu lực.

## Xuất hình (Cài đặt → Xuất hình)
- **Sơ đồ màn hình**: các màn hình vẽ đúng vị trí thật, số to, độ phân giải, nhãn *chính*; **bấm vào màn hình** → Program tự mở toàn màn hình trên đó. Chọn *Cửa sổ thường* để tự kéo.
- **Nhận diện lại màn hình** sau khi cắm máy chiếu / màn hình phụ; **Hiện số trên từng màn hình**: mỗi màn hình hiện khung lớn với số, độ phân giải (màn hình đang xuất Program có nền đỏ).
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
| P L S Z D H K E | Công cụ trình chiếu (khi thanh ✏ mở); Esc tắt; Ctrl/⌘+Z hoàn tác |
| Nhấp đúp ô | Lên sóng ngay |
| Chuột phải ô | Đổi tên, FX, PiP, tự chuyển trang, xoá… |

## Chưa có (giai đoạn sau)
- Máy chủ TURN cho khách ở mạng quá chặt.
- Replay.
- NDI, quay cửa sổ, nhận diện màn hình và thời tiết chưa thử trên máy thật (container build là Linux, không có Internet ra ngoài) — cần anh test và báo lỗi.

## Dev
```bash
cargo test --lib
cargo run --release
```
Thử khách mời không cần giao diện: `cargo run --release --example guest_probe -- <stream_id>` (in trạng thái, số khung hình, mức tiếng; lưu ảnh khung hình).

Có thể chỉ định FFmpeg bằng biến môi trường `HAIDANGSHOW_FFMPEG=/đường/dẫn/ffmpeg`.
