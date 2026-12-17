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

## Tính năng mới (đợt 10 tính năng)
| # | Tính năng | Dùng ở đâu |
|---|---|---|
| 1 | Chuyển cảnh **DIP** (qua màu), **IRIS**, **CUBE**, **STINGER** (video alpha) | Cột chuyển cảnh |
| 2 | **Nguồn dữ liệu** cho Tên khách / Chữ chạy: Excel, CSV, Google Sheets, RSS, JSON, XML, text; chọn dòng, Auto Next, Lặp, tự tải lại | Lớp phủ → Tên khách / Chữ chạy → *Nguồn dữ liệu* |
| 3 | **Tally** trên điện thoại cho người quay (đỏ = on air, kể cả PiP/bố cục; xanh = preview) + cửa sổ **MultiView** | Điều khiển từ xa → *Đèn Tally*; nút MultiView trên đầu |
| 4 | Khung hình **9:16, 1:1, 4K, tuỳ chỉnh**; nguồn lệch tỷ lệ dùng **Fit + Blur** | Cài đặt → Độ phân giải; chuột phải ô nguồn |
| 5 | **Preset**: lưu / mở cả buổi sản xuất (`.hds`), 10 file gần đây. Không lưu stream key, mã điều khiển | Nút Preset trên đầu |
| 6 | Nguồn mạng: **SRT** (listener/caller, mật khẩu), RTSP, RTMP, HLS, UDP, tự kết nối lại | Thêm nguồn → Mạng |
| 7 | **Bus A–G** (mỗi bus 1 card âm thanh), chọn nguồn vào bus, mix-minus; mỗi nguồn có **Gate, EQ 3 dải, Compressor** | Audio Mixer → *Bus A–G*; nút FX dưới fader |
| 8 | **Instant Replay**: giữ 20 s gần nhất của từng camera trong RAM, đánh dấu (M), phát lại 25–100 % (R), tự lên sóng rồi quay về | Chân trang → Replay |
| 9 | **PTZ VISCA over IP** (Sony UDP 52381, TCP 5678, UDP 1259): bàn di chuyển, zoom, lấy nét, 8 preset; **MIDI** (APC mini, nanoKONTROL, X-Touch…) gán nút kiểu "học" | Chân trang → PTZ / MIDI |
| 10 | **Camera ảo**: Program qua NDI → *NDI Virtual Input* thành webcam cho Zoom/Meet/Teams; tiếng qua bus sang BlackHole | Nút Camera ảo trên đầu |

## Tính năng mới (đợt 2)
| Tính năng | Dùng ở đâu |
|---|---|
| **Phím Stream Deck "tên kế tiếp"**, đồng hồ âm lượng trong **MultiView**, **preset PTZ theo từng nguồn**, tally kiểu vMix (TCP 8099) | Stream Deck / MultiView / PTZ |
| **Trễ tiếng từng kênh** (0–1000 ms, khớp tiếng với hình) và **nghe trước PFL** trên tai nghe | Audio Mixer → FX / PFL dưới fader |
| **Trả hình cho khách mời**: khách thấy Program + nghe mix-minus (không nghe lại tiếng mình) | Bật ở từng khách mời |
| **Bàn tương tác**: bình luận khán giả (Social Stream Ninja hoặc gõ tay / API), chọn 1 bình luận lên hình | Chân trang → Tương tác → Bình luận |
| **Bình chọn** trên màn hình (khán giả gõ 1/2/3 hoặc A/B/C trong chat) và **bốc thăm may mắn** (quay tên, tự bỏ người đã trúng) | Tương tác → Bình chọn / Bốc thăm |
| **Màn hình chờ** đếm ngược theo phút hoặc **đến giờ** (vd 19:30) | Tương tác → Màn hình chờ |
| **Bản dọc 9:16 song song**: ghi file và/hoặc phát TikTok/Reels/Shorts cùng lúc với bản ngang, kéo khung cắt khi đang chạy | Ghi hình → *Bản dọc 9:16 song song* |
| **Macro** (chuỗi lệnh có thời gian chờ) + **lịch hẹn giờ** (chạy 1 lần hoặc hằng ngày); **Alt/⌥ + 1…9** chạy macro | Tương tác → Macro & hẹn giờ |
| **An toàn sóng**: nút **SLATE** (màn hình tạm dừng, ⌘⇧S), **tự chuyển nguồn dự phòng** khi camera mất tín hiệu, **checklist trước khi lên sóng** | Nút SLATE trên đầu; Tương tác → An toàn sóng; chuột phải ô nguồn → Nguồn dự phòng |
| **Graphic OGraf** (chuẩn EBU, `.ograf.json`): dùng như template HTML cho Tên khách, có nút bước tiếp và hành động riêng của graphic. Mẫu: `examples/ograf-lower-third/` | Lớp phủ → Tên khách → 🌐 Template HTML → chọn file `.ograf.json` |
| **Tách nền AI không cần phông xanh** (Apple Vision, macOS 12+): Nhanh / Cân bằng / Đẹp nhất, ngưỡng cắt, mềm viền; dùng chung với chroma key, chỉnh màu | FX / Key → *Tách nền AI* |

Lệnh API mới (`http://IP:8090/api/cmd?k=MÃ&action=…`):

| action | Tham số |
|---|---|
| `comment` | `op=add&name=&text=&platform=` (thêm `&show=1` để lên hình) · `op=show|latest|next|hide|clear` |
| `poll` | `op=vote&choice=1` · `op=close|reset|on|off|toggle` |
| `draw` | `op=start|hide` |
| `countdown` | `op=on&minutes=5` hoặc `op=on&until=19:30` · `op=add&minutes=1` (cộng thêm khi đang chạy) · `op=off` |
| `slate` | `op=on|off|toggle` |
| `macro` | `n=1` hoặc `name=Mở màn` · `op=stop` |
| `template` | `op=next|reload` · `op=action&id=ID` (hành động OGraf) |

Bình luận trực tiếp từ YouTube/Facebook/TikTok: cài Social Stream Ninja (extension), bật *Enable remote API control* và *Send chat messages to API server*, dán session ID (hoặc cả link dock) vào ô *Session ID* ở thẻ Bình luận.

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
- File Office được chuyển sang PDF bằng **LibreOffice** (miễn phí, nhanh và không hỏi quyền — nên cài) → nếu không có thì bằng app của chính file: PowerPoint/Word/Excel cho file Office, Keynote/Pages/Numbers cho file Apple. PDF mở thẳng. Lần đầu vài giây, lần sau mở ngay (bộ nhớ đệm).
- Ô nguồn ghi rõ đang làm gì: *Đang tải file từ iCloud…*, *Đang mở bằng PowerPoint… (lần đầu macOS hỏi quyền điều khiển: bấm OK)*. Với Microsoft Office, app làm việc trên bản sao trong thư mục riêng của Office nên Office không hiện hộp “Cấp quyền truy cập file”.

### Ảnh, video, file trên iCloud
- Ảnh và video được mở ở nền: kéo thả ảnh chụp màn hình 5K/6K hay video dài không làm đứng app. Ảnh quá lớn được thu về tối đa 4K (đủ nét để zoom/cắt). Hỗ trợ PNG, JPG, WebP, GIF, BMP và HEIC/TIFF (qua công cụ có sẵn của macOS).
- File nằm trên iCloud chưa tải về máy (Desktop & Documents bật iCloud, *Tối ưu dung lượng Mac*): app tự yêu cầu tải về và chờ tối đa 2 phút. Nếu vẫn lỗi: Finder → chuột phải file → **Tải về ngay**, rồi thêm lại.
- macOS chặn đọc thư mục: Cài đặt hệ thống → Quyền riêng tư & Bảo mật → **Tệp và thư mục** → bật Haidangshow Mixer.
- Tên file tiếng Việt từ macOS được chuẩn hoá (không còn lỗi dấu kiểu “Baó caó”).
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
- **⊞ Theo nhóm / ➖ 1 hàng**: chế độ 1 hàng xếp mọi nguồn trên một dải ngang (cuộn ngang), ô to theo chiều cao còn trống. Chip lọc nhóm vẫn dùng được.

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
| ○ Khoanh · ➖ Gạch chân · ➡ Mũi tên · ⬜ Khung | O · U · A · R | Kéo chuột để khoanh vùng biểu đồ, gạch chân (giữ Shift = nằm ngang), chỉ mũi tên, đóng khung |
| 💬 Chú thích | T | Gõ chữ vào ô *Chú thích* rồi bấm lên slide để đặt nhãn màu |
| ⌫ Tẩy | E | Xoá nét / hình / chú thích chạm vào |
Thêm: **Bảng đen / Bảng trắng** che Program để giảng bài, ⟲ hoàn tác (Ctrl/⌘+Z), 🗑 xoá nét, Esc tắt công cụ. Phím công cụ chỉ chạy khi thanh ✏ đang mở.

## Lớp phủ (✨ ở chân trang hoặc dưới Program)
Đè lên Program, máy chiếu, bản ghi và NDI. Mỗi thẻ có công tắc Hiện/Ẩn.
| Thẻ | Có gì |
|---|---|
| 🏆 Tỷ số | **Chọn môn** (xem bảng dưới), **tên giải**, tên + màu 2 đội, **logo 2 đội + logo giải**, ↺ Hoàn tác, đổi bên; **đồng hồ trận** (bóng đá / bóng rổ: đếm lên/đếm ngược, bù giờ "+3"); 2 kiểu bảng: **1 thanh** (trên giữa) hoặc **2 dòng** (góc màn hình, hiện **cột từng set**) |
| 👤 Tên khách / tiêu đề | Họ tên + chức danh, trượt vào **và trượt ra**; **18 mẫu dựng sẵn** (xem ảnh thu nhỏ với chính tên khách) hoặc **mẫu từ file của bạn**: khung PNG, video nền trong suốt, template HTML CasparCG/SPX — xem mục dưới |
| 🕒 Giờ · Ngày · Âm lịch | Giờ (có/không giây), thứ + ngày dương, **âm lịch Việt Nam** (can chi, tháng nhuận), vị trí, **thời tiết** (Open-Meteo, miễn phí, tự cập nhật 15 phút) |
| ⏱ Đồng hồ | Đếm ngược (1–30 phút hoặc mm:ss) / bấm giờ; đỏ khi sắp hết, nhấp nháy HẾT GIỜ; "Số thật to" |
| 📰 Chữ chạy | Nhãn + nội dung, tốc độ, chạy ở **chân** hoặc **đỉnh** màn hình |
| 🖼 Logo | PNG trong suốt, 9 vị trí + lệch %, cỡ %, độ đậm |
| 📱 Điều khiển từ xa | Xem mục dưới |

### Mẫu tiêu đề (thẻ 👤 Tên khách / tiêu đề)
**Mẫu dựng sẵn** (bấm ảnh thu nhỏ để chọn; màu, font, vị trí theo *Kiểu*, mặc định cam–xanh F88):

| Mẫu | Dùng cho |
|---|---|
| Cổ điển · Bản tin · Tin nóng · Dải ngang | Bản tin, tin nhanh (Bản tin / Tin nóng có **nhãn** "TRỰC TIẾP", "TIN NÓNG" sửa được) |
| Thể thao · Nhãn gọn | Bình luận thể thao, MC sân bãi |
| Doanh nghiệp · Hai tầng lệch · Thẻ trắng · Thanh dọc | Hội nghị, đào tạo, livestream bán hàng |
| Tối giản · Kính mờ · Bo tròn (có chữ viết tắt tên) · Viền sáng | Talk, podcast, sự kiện trẻ |
| Talk show · Sang trọng | Phỏng vấn, lễ, gala |
| Giữa màn · Tiêu đề lớn | Tên chương trình / chủ đề giữa màn hình |

**Mẫu từ file của bạn** (lấy từ các kho có sẵn):

| Loại | File | Cách chạy |
|---|---|---|
| 🖼 Khung PNG | PNG nền trong suốt (Canva, Freepik, Envato…) | Khung đặt theo *Kiểu → vị trí*; chỉnh **rộng khung %**, chỗ bắt đầu chữ (% của khung), giãn dòng |
| 🎞 Video trong suốt | **ProRes 4444 .mov**, **WebM VP9/VP8 có alpha**, QuickTime Animation | Bật = video phát từ đầu, chữ hiện sau *N* giây tại vị trí % chọn; phát 1 lần (giữ khung cuối) hoặc lặp. Video mp4 H.264 **không có nền trong suốt** — app sẽ báo |
| 🌐 Template HTML | Template **CasparCG / SPX** (`.html`, giữ nguyên thư mục) | Chạy trong Chrome/Edge ẩn, nền trong suốt. Bật = `play()`, đổi chữ = `update()`, tắt = `stop()` (chờ 1,5 s cho hiệu ứng ra), nút **Bước tiếp** = `next()`. Họ tên → `f0`, chức danh → `f1`; các ô khác (`f2`…) app đọc từ `SPXGCTemplateDefinition` và cho sửa |

Lưu ý: template HTML cần **Chrome hoặc Edge** trên máy (như nguồn Website). Trang *Lớp phủ OBS* chỉ có phần đồ hoạ vẽ sẵn, không kèm video/HTML. Mỗi template là một kiểu tự viết: nếu template không theo chuẩn `update/play/stop` thì sẽ không nhận chữ (cần thử với từng template).

Điều khiển từ xa: `action=lower&name=...&title=...&design=sport` (mã mẫu: classic, news, minimal, glass, sport, pill, corporate, split, center, band, neon, talk, stack, breaking, elegant, card, chapter, tag; image/video/html khi đã chọn file).

### Tỷ số theo môn
Nút **+** (hoặc chạm trên điện thoại) = bên đó **thắng pha bóng**: app tự cộng điểm, tự đóng set/ván, tự chuyển giao bóng (● vàng cạnh tên).

| Môn | Luật mặc định (sửa được ở ⚙ Luật tính điểm) | Trên bảng |
|---|---|---|
| Bóng đá | Tỷ số, hiệp, đồng hồ trận | Thẻ đỏ cạnh tên |
| Bóng rổ | +1 / +2 / +3, Q1–Q4, đếm ngược 10 phút | Lỗi đồng đội (F) |
| Bóng chuyền | Set 25, set 5 tới 15, cách 2, best of 5 | Cột điểm từng set, số set thắng |
| Tennis | 0-15-30-40-AD (hoặc golden point), game, set 6, tie-break 6-6, tuỳ chọn super tie-break 10 điểm | Cột game từng set |
| Pickleball | Game 11, cách 2, best of 3; **side-out**: chỉ bên giao ghi điểm, người giao 1-2, mở đầu 0-0-2 (tắt được → rally) | "Gọi điểm 4-2-1" |
| Cầu lông | Ván 21, cách 2, trần 30, best of 3 | Cột từng ván |
| Bóng bàn | Ván 11, cách 2, best of 5, đổi giao mỗi 2 quả (10-10: mỗi quả) | Cột từng ván |

Ở set quyết định, *Set kế ▶* đóng set ngay theo tỷ số hiện tại (bỏ cuộc, trọng tài quyết). Hết trận hiện **KẾT THÚC**.

**🎨 Kiểu** (mở trong từng thẻ): font, cỡ (40–250%), màu chữ / nền / nhấn, độ đậm nền (0 = chỉ chữ, có bóng chữ), bo góc, đổ bóng, **9 vị trí** + lệch ngang/dọc theo %.
- Font có sẵn, đủ dấu tiếng Việt: Be Vietnam Pro, Inter, Roboto Condensed (thể thao), Oswald (tiêu đề), Montserrat, Noto Serif; hoặc **Font từ file** .ttf/.otf.
- **🎨 Mẫu nhanh**: F88 (xanh #003A70 · cam #F37021), Thể thao, Bản tin, Tối giản, Sang trọng — áp cho mọi lớp phủ một lần.
- Lớp phủ chỉ vẽ lại khi có thay đổi (đồng hồ: 1 lần/giây); phần tĩnh được giữ sẵn nên chữ chạy chỉ tốn ~2 ms/khung 1080p.

## Hình dạng PiP & khung người (🔲 PiP / Bố cục)
- Mỗi PiP chọn nhanh **Chữ nhật · Vuông · Tròn · Thoi · Dọc (9:16, camera điện thoại)**; viền và màu viền giữ nguyên; *Bo góc* chỉ hiện với chữ nhật/vuông/dọc.
- Nút **Trên trái / Trên phải / Dưới trái / Dưới phải** đặt PiP vào góc, cách mép đều nhau. Đổi hình dạng thì PiP tự nằm gọn trong khung hình.
- Ở **Bố cục**, mục *Khung người* đổi ô diễn giả / khách sang tròn, vuông hoặc thoi (đặt giữa ô).

## Thanh trạng thái trên khung PROGRAM
| Mục | Ý nghĩa |
|---|---|
| ● Tín hiệu tốt / yếu / kém (xanh · vàng · đỏ) | Gộp cả chuỗi: nguồn đang lên sóng có gửi hình đều không, máy dựng đủ FPS không, livestream theo kịp không. Rê chuột để xem lý do và cách xử lý. |
| `30 fps` | Số hình/giây máy dựng được thật (xanh ≥ 95% mục tiêu, vàng ≥ 80%, đỏ thấp hơn). |
| ⏱ 02:15 | Nguồn hiện tại đã lên sóng bao lâu (đếm lại khi đổi nguồn). |
| 🔊 -18 dB / 🔇 Không tiếng | Có tiếng trên kênh tổng trong 3 giây gần nhất hay không. |
| LIVE 00:12:03 · 4,5 Mb/s | Chỉ hiện khi đang phát: thời gian phát và tốc độ gửi lên mạng. |

## Bố cục khung hình (⊞ dưới Program, hoặc 🔲 PiP / Bố cục)
| Bố cục | Dùng khi |
|---|---|
| Toàn màn hình | Chỉ hình Program |
| **Chia đôi** | Slide/biểu đồ một nửa, diễn giả một nửa |
| Nội dung lớn | Slide 2/3, diễn giả 1/3 khung đứng |
| Cột khách | Slide lớn + cột tối đa 6 khách (16:9) |
| Lưới khách | Chỉ khách mời, xếp lưới (talkshow, hội thảo) |
- Các ô **trượt mượt** khi đổi bố cục (chỉnh 0–2 giây); người mới trượt vào từ cạnh gần nhất.
- Slide/tài liệu đang lên Program nằm trong ô nội dung — CUT/AUTO và chuyển trang vẫn chạy trong ô đó.
- Chọn người (thứ tự = thứ tự tick), người bên trái/phải, màu nền (mặc định xanh F88 #003A70), bo góc, viền, **tên dưới mỗi người**.
- Phím **L** (khi thanh ✏ đóng) đổi bố cục kế tiếp. API: `action=layout&kind=split|wide|sidebar|grid|full&people=1,7&side=left`.

## Chế độ diễn giả tự điều khiển
- **Trên màn chiếu** (màn cảm ứng, TV tương tác hoặc chuột ở màn thứ 2): đưa chuột/chạm xuống cạnh dưới → hiện **thanh diễn giả**: ◀ ▶ slide, chạm tên nguồn để lên sóng (có hiệu ứng), đổi bố cục, bút / dạ quang / khoanh / mũi tên / laser / tẩy, hoàn tác, xoá. Thanh chỉ là giao diện, **không vào bản ghi, livestream, NDI**. Tắt ở ▼ cạnh ⏏ → *Thanh diễn giả trên màn chiếu*.
- **Trên iPad / máy tính bảng**: trang **Vẽ iPad** (`/draw`) — xem hình Program trực tiếp (~4 hình/giây, chỉ tạo ảnh khi trang đang mở), vẽ bằng Apple Pencil hoặc ngón tay: bút, dạ quang, khoanh, gạch chân, mũi tên, khung, chữ, tẩy; nét hiện lên màn hình đang phát ngay khi đang vẽ. Hàng dưới: ◀ ▶ slide, **Lên sóng** (chạm nguồn = AUTO sang nguồn đó), **Bố cục**. Nút *Chỉ bút* bỏ qua tay chạm (chống chạm nhầm lòng bàn tay).
  - **⛶ Toàn màn hình** và **▲ Ẩn thanh**: giấu hết thanh nút, hình Program phủ kín màn hình; còn một thanh nổi nhỏ ở góc (◀ ▶, hoàn tác, đổi bút, ⛶, ☰ Hiện) tự mờ đi sau 3 giây. iPad nhớ chế độ này cho lần sau. Nếu Safari không cho toàn màn hình: Chia sẻ → *Thêm vào MH chính* rồi mở từ biểu tượng đó.

## Người từ Zoom / Teams / Google Meet
App không đăng nhập Zoom thay bạn; máy vẫn chạy Zoom bình thường, rồi lấy hình theo 1 trong 2 cách (tab 👤 Khách mời có hướng dẫn):
1. **NDI từng người** (đẹp nhất, mỗi người một nguồn có tiếng): có trên **Zoom Rooms** (quản trị viên bật *Allow NDI* trong web portal: Room Management → Zoom Rooms → Account Settings → Meeting; Room phải là host) và Teams (quản trị viên bật NDI trong chính sách cuộc họp). ⚠ Cần kiểm tra: tài khoản Zoom thường có thể không có NDI.
2. **Quay cửa sổ Zoom + cắt từng người**: Zoom để Gallery, ẩn khung tự xem → thêm cửa sổ Zoom (tab NDI / Màn hình) → chuột phải ô nguồn → **✂ Cắt khung**: chọn ô trong lưới 2×2 / 3×3 / 4×4 hoặc kéo thanh cắt trái/trên/phải/dưới. Thêm người: **➕ Nhân bản** rồi cắt ô khác (mỗi bản là một luồng quay riêng, tốn thêm CPU; bản sao tự tắt tiếng).

Sau đó vào Bố cục → tick các người → *Cột khách* hoặc *Lưới khách*. Khách không dùng Zoom thì mời bằng link/QR (mục Khách mời) — không cần cài app.

## Điều khiển từ xa (điện thoại, Companion, Stream Deck, app tỷ số…)
Lớp phủ → 📱 Điều khiển từ xa → bật, chọn trang rồi quét **mã QR** bằng điện thoại cùng Wi-Fi/LAN:
- **Bảng điều khiển** (`/`): CUT/AUTO/FTB, chọn nguồn, đổi trang, tỷ số, đồng hồ, tên khách, chữ chạy, bật/tắt lớp phủ, laser/tiêu điểm.
- **Chấm điểm** (`/score`): 2 ô lớn, **chạm bên thắng pha bóng**; ↺ Hoàn tác, −1, đổi giao, set kế, đổi bên, trận mới; chọn môn, sửa tên đội/giải/luật. Bóng rổ có +2/+3/lỗi, bóng đá có thẻ đỏ + đồng hồ. Nhiều điện thoại mở cùng lúc được (trọng tài + bàn kỹ thuật), tất cả đồng bộ.
- **Lớp phủ OBS** (`/overlay`): trang nền trong suốt cho OBS Browser Source (1920 × 1080) — xem mục Livestream.
- **Vẽ iPad** (`/draw`): bàn diễn giả — xem mục Chế độ diễn giả.
- **Stream Deck** (`/deck`): bàn phím 5×3 kiểu Stream Deck ngay trên điện thoại / iPad — xem mục Stream Deck.

API cho phần mềm khác (GET, mọi lệnh cần `k=` mã truy cập hiện trong app; nút *Copy API mẫu*):
```
http://IP:8090/api/state?k=MA                                  trạng thái (JSON)
http://IP:8090/api/cmd?k=MA&action=score&team=a&delta=1        +1 điểm đội A (team=b, delta=-1, set=3)
http://IP:8090/api/cmd?k=MA&action=point&team=a                đội A thắng pha bóng (tự tính set, giao bóng)
http://IP:8090/api/cmd?k=MA&action=undo                        hoàn tác thao tác tính điểm
http://IP:8090/api/cmd?k=MA&action=next_set                    đóng set / ván hiện tại
http://IP:8090/api/cmd?k=MA&action=serve&team=b                giao bóng cho B (bỏ team = đổi bên giao)
http://IP:8090/api/cmd?k=MA&action=swap                        đổi bên (tên, màu, logo, điểm, set)
http://IP:8090/api/cmd?k=MA&action=sport&name=volleyball       football|basketball|volleyball|tennis|pickleball|badminton|tabletennis|other
http://IP:8090/api/cmd?k=MA&action=rules&best_of=5&points=25&last=15   cap=30, side_out=1, doubles=1, golden=1
http://IP:8090/api/cmd?k=MA&action=foul&team=a                 lỗi đồng đội bóng rổ (delta=-1); red = thẻ đỏ bóng đá
http://IP:8090/api/cmd?k=MA&action=score_reset                 trận mới
http://IP:8090/api/cmd?k=MA&action=show&item=score&on=toggle   item: logo|info|timer|score|lower|ticker|all; on: 1|0|toggle
http://IP:8090/api/cmd?k=MA&action=lower&name=Nguyễn%20Văn%20A&title=Giám%20đốc&design=news   design: mẫu tiêu đề (không bắt buộc)
http://IP:8090/api/cmd?k=MA&action=set&key=ticker.text&value=...  key: lower.name|lower.title|ticker.text|ticker.label|score.team_a|score.team_b|score.period|score.league|score.added|score.a|score.b|info.place|timer.label|timer.duration
http://IP:8090/api/cmd?k=MA&action=timer&op=toggle             op: start|pause|toggle|reset
http://IP:8090/api/cmd?k=MA&action=match&op=toggle             đồng hồ trận; op: start|pause|toggle|reset
http://IP:8090/api/cmd?k=MA&action=theme&name=sport            name: f88|sport|news|minimal|luxury
http://IP:8090/api/cmd?k=MA&action=cut      (auto, ftb)
http://IP:8090/api/cmd?k=MA&action=preview&n=2                 (program&n=2 = cắt thẳng; program&n=2&tr=auto = có hiệu ứng)
http://IP:8090/api/cmd?k=MA&action=layout&kind=split&people=1   bố cục: full|split|wide|sidebar|grid|next; side=left|right
http://IP:8090/api/cmd?k=MA&action=page&delta=1
http://IP:8090/api/cmd?k=MA&action=ink&tool=laser              tool: off|pointer|laser|spotlight|zoom|pen|highlighter|chalk|circle|underline|arrow|rect|text|eraser; op=clear|undo
http://IP:8090/api/cmd?k=MA&action=ink_stroke&tool=circle&color=f37021&w=6&pts=1000,1000;4000,3000&done=1   vẽ (toạ độ 0–10000); text=… cho chú thích
http://IP:8090/api/cmd?k=MA&action=rec&op=toggle               ghi hình; op: on|off|toggle
http://IP:8090/api/cmd?k=MA&action=live&op=toggle              livestream; op: on|off|toggle
http://IP:8090/api/cmd?k=MA&action=pip&slot=1&op=toggle        PiP 1–4; shape=rect|square|circle|diamond|portrait; n=nguồn
http://IP:8090/api/cmd?k=MA&action=mute&n=7                    tắt/bật tiếng nguồn 7; op: on|off|toggle (on = tắt tiếng)
http://IP:8090/api/cmd?k=MA&action=transition&kind=next        kiểu chuyển cảnh: CUT|FADE|WIPE|SLIDE|PUSH|ZOOM|next
http://IP:8090/api/cmd?k=MA&action=lock                        khoá / mở khoá Program
http://IP:8090/api/cmd?k=MA&action=data&target=lower&op=next     nguồn dữ liệu; target: lower|ticker; op: next|prev|reload|row&n=3
http://IP:8090/api/cmd?k=MA&action=replay&op=now               replay; op: mark|play|now|stop; i=lần đánh dấu, speed=0.5, angle=1
http://IP:8090/api/cmd?k=MA&action=ptz&cam=1&preset=2          gọi preset PTZ 1–8 (op=home = về giữa)
http://IP:8090/tally?k=MA&n=1                                  trang Tally cho camera 1
http://IP:8090/program.jpg?k=MA                                ảnh Program hiện tại (JPEG)
```
Bitfocus Companion: module *Generic HTTP* → GET URL ở trên. Đổi mã truy cập thì link cũ hết hiệu lực. Mã mới dài 8 ký tự; một máy nhập sai mã 10 lần trong 1 phút sẽ bị chặn 1 phút (máy khác vẫn dùng bình thường).

`/api/state` còn có `rec`, `live`, `status` (fps, tín hiệu 0/1/2, thời gian on-air, có tiếng), `pips`, `audio` (nguồn có tiếng + đang tắt tiếng), `transition`, `ink_tool`, `page` (trang tài liệu đang chiếu).

`/api/state` có thêm mục `board` (môn, điểm đang hiện "AD"/"40", set, set thắng, bên giao, gọi điểm pickleball, người thắng) để app/đồ hoạ khác dùng.

## Stream Deck & Stream Deck Mobile
Hai cách, dùng cùng một bộ nút (nút đổi màu theo trạng thái thật: viền **đỏ = đang phát**, **xanh = preview**, REC/LIVE nhấp nháy kèm thời gian, tỷ số, giờ trận, FPS…):

**1. Plugin Stream Deck** (Stream Deck thật hoặc Stream Deck Mobile; cần app Stream Deck **7.1+** trên Mac)
1. Tải file `com.haidangshow.mixer.streamDeckPlugin` → bấm đúp → app Stream Deck tự cài.
2. Trong Haidangshow: Lớp phủ → 📱 Điều khiển từ xa → bật → tab **Stream Deck** → **Copy link cho plugin**.
3. App Stream Deck: cột bên phải có nhóm **Haidangshow Mixer** → kéo nút vào bàn phím (vd. thư mục *Haidangshow*) → ô **Link mixer** dán link → thấy chấm xanh "Đã kết nối" là xong. Link dùng chung cho mọi nút.
4. Mỗi nút có cài đặt riêng (Nguồn số mấy, PiP nào, hình dạng, công cụ, đội…); danh sách nguồn hiện đúng tên trong mixer.

Nút có sẵn: Nguồn hình (Preview / Program CUT / Program AUTO), CUT, AUTO, Màn đen, Kiểu chuyển cảnh, REC, LIVE, Chuyển slide, Công cụ trình chiếu (laser, bút, phấn, tiêu điểm, phóng to, khoanh, mũi tên…), Xoá/hoàn tác nét vẽ, Bố cục, PiP, Lớp phủ, Đồng hồ/giờ trận, Tỷ số (+1/−1/thắng pha/hoàn tác/set mới/đổi sân), Tắt/bật tiếng, Khoá Program, Trạng thái (FPS + tín hiệu), Lệnh tuỳ chỉnh (`action=...`).

Gợi ý xếp 15 nút (5×3, giống trang `/deck`):

| | 1 | 2 | 3 | 4 | 5 |
|---|---|---|---|---|---|
| Hàng 1 | Nguồn 1 | Nguồn 2 | Nguồn 3 | Nguồn 4 | Trạng thái |
| Hàng 2 | Nguồn 5 | Nguồn 6 | Kiểu chuyển cảnh | AUTO | CUT |
| Hàng 3 | REC | LIVE | Bố cục | PiP 1 | Màn đen |

**2. Trang `/deck`** (không cần cài gì): tab **Stream Deck** → quét QR bằng điện thoại/iPad. 3 trang nút: *Điều khiển*, *Trình chiếu*, *Thể thao*. **✎ Sửa nút** → chạm nút để đổi chức năng, thêm/đổi tên trang, đổi lưới (5×3, 4×3, 3×4, 4×2, 8×4). Bố cục lưu trên từng máy. iPhone: Chia sẻ → *Thêm vào MH chính* để mở toàn màn hình.

Mixer và máy chạy Stream Deck khác nhau thì dùng IP trong link (cùng Wi-Fi/LAN); cùng một máy thì link `http://127.0.0.1:8090/?k=MÃ` cũng được.

## 📡 Livestream & OBS (chân trang → Livestream, hoặc nút 📡 LIVE cạnh REC)
- **Nơi phát**: YouTube (rtmp://a.rtmp.youtube.com/live2), Facebook (rtmps://live-api-s.facebook.com:443/rtmp/), TikTok (dán Server URL + khoá từ TikTok LIVE Producer — tài khoản cần đủ điều kiện live bằng phần mềm), RTMP khác (Twitch, Restream, máy chủ riêng). Bật nhiều nơi cùng lúc được. Dán cả URL đầy đủ vào ô khoá cũng được.
- **Mã hoá 1 lần, phát nhiều nơi** (FFmpeg tee): thêm nơi phát chỉ tốn mạng, không tốn CPU/GPU. Mac dùng chip mã hoá Apple (VideoToolbox), CBR, keyframe 2 s, không B-frame — đúng khuyến nghị YouTube/Facebook. Program chỉ đọc từ GPU **1 lần/khung** rồi chia cho REC, NDI và livestream.
- **Chất lượng**: 1080p 6 Mbps · 1080p 4,5 Mbps · 720p 3 Mbps · 480p 1,2 Mbps (4G). App ghi *Upload cần ≥ … Mbps* theo số nơi phát.
- **Tự nối lại** khi rớt mạng (2 s, 4 s… tối đa 30 s). Trạng thái: thời gian LIVE, tốc độ (< 0,95x = máy/mạng không kịp), khung rớt, nơi phát lỗi.
- Khoá luồng chỉ lưu trên máy, hiện dạng ••••, và bị che trong mọi thông báo lỗi.

**Kết nối OBS** (để OBS phát / ghép thêm cảnh):
1. **UDP (khuyên dùng, cùng máy hoặc cùng LAN)**: bật *Gửi Program vào OBS* → trong OBS: Nguồn **+** → **Media Source** → bỏ *Local File* → Input `udp://127.0.0.1:9000`, Input Format `mpegts`. OBS ở máy khác: nhập IP máy OBS. Có thể vừa phát YouTube vừa gửi OBS.
2. **NDI**: ⚙ Cài đặt → NDI → bật; OBS cài plugin DistroAV → nguồn NDI "Haidangshow Program".
3. **Chỉ lớp phủ** (tỷ số, tên khách, giờ… nền trong suốt): bật Điều khiển từ xa → chọn *Lớp phủ OBS* → Copy link → OBS: Nguồn **+** → **Browser**, dán link, 1920 × 1080. Ảnh chỉ được tạo khi có trang đang mở (không tốn tài nguyên lúc bình thường), cập nhật ~8 lần/giây — chữ chạy nên dùng cách 1 hoặc 2 nếu cần mượt.

FFmpeg đóng gói không có SRT, nên dùng UDP/NDI để vào OBS.

## Xuất hình (Cài đặt → Xuất hình)
- **Sơ đồ màn hình**: các màn hình vẽ đúng vị trí thật, số to, độ phân giải, nhãn *chính*; **bấm vào màn hình** → Program tự mở toàn màn hình trên đó. Chọn *Cửa sổ thường* để tự kéo.
- **Nhận diện lại màn hình** sau khi cắm máy chiếu / màn hình phụ; **Hiện số trên từng màn hình**: mỗi màn hình hiện khung lớn với số, độ phân giải (màn hình đang xuất Program có nền đỏ).
- Màn hình đã chọn bị rút ra: tự quay về cửa sổ thường và báo ⚠.
- Cỡ chữ giao diện: Nhỏ / Vừa / Lớn / Rất lớn. Cỡ ô nguồn: thanh trượt dưới cùng.

## Hiệu năng (Cài đặt, cạnh Độ phân giải / FPS)
- **Hình Program/REC/LIVE luôn chạy đủ FPS đã chọn** (30/60); các tùy chọn dưới chỉ giảm tải phần giao diện.
- **Giao diện: 15 / 30 / 60** — tốc độ vẽ lại cửa sổ điều khiển (mặc định 30). Máy yếu chọn 15. Khi mở màn chiếu, giao diện tự chạy đủ FPS để màn chiếu mượt.
- **Hình thu nhỏ trực tiếp**: nguồn không lên sóng / không ở Preview chỉ cập nhật 8 hình/giây; tắt đi thì ô nguồn đứng hình, tiết kiệm GPU nhất.
- Bên trong: nguồn không dùng không bị tải lên GPU mỗi khung; đọc hình ra REC/LIVE theo kiểu đường ống (trễ 1 khung ≈ 33 ms, không cảm nhận được) để GPU và CPU không chờ nhau.

## Phím tắt (F1 hoặc nút ? để xem trong app)
| Phím | Việc |
|---|---|
| 1–9 | Chọn Preview |
| Shift+1–9 | Cắt thẳng lên Program |
| Space / Enter | AUTO (chuyển cảnh) |
| C | CUT |
| B | FTB (fade to black) |
| ← → / PgUp PgDn | Đổi trang tài liệu |
| P L S Z D H K E · O U A R T | Công cụ trình chiếu (khi thanh ✏ mở); Esc tắt; Ctrl/⌘+Z hoàn tác |
| L (thanh ✏ đóng) | Đổi bố cục kế tiếp |
| T-bar | Kéo hết cỡ là xong chuyển cảnh, tay cầm nằm lại ở cuối; lần sau kéo ngược về để chuyển tiếp (như bàn ATEM/vMix) |
| M / R | Replay: đánh dấu / phát lại lần đánh dấu cuối (khi đã thêm nguồn Replay) |
| Nhấp đúp ô | Lên sóng ngay |
| Chuột phải ô | Đổi tên, FX, ✂ cắt khung / nhân bản, PiP, tự chuyển trang, xoá… |

## Chưa có (giai đoạn sau)
- Máy chủ TURN cho khách ở mạng quá chặt.
- Replay, PTZ, MIDI, SRT, camera ảo đã test trên Linux (camera PTZ giả lập, ffmpeg); chưa thử trên camera PTZ / bộ MIDI / máy Mac thật.
- Livestream đã test thật với máy chủ RTMP + đầu nhận UDP cục bộ (Linux, x264); chưa phát thử lên YouTube/Facebook/TikTok thật và chưa chạy VideoToolbox trên Mac.
- Bàn diễn giả iPad đã test bằng giả lập iPad Pro (Chromium); chưa thử Safari + Apple Pencil thật.
- Chưa kết nối trực tiếp vào phòng Zoom bằng Zoom SDK (dùng NDI hoặc quay cửa sổ như trên).
- Đợt 2: tách nền AI chỉ có trên macOS 12+ và mới chạy thử trong CI (máy mac ảo, ảnh tổng hợp), chưa thử với camera thật; bình luận Social Stream Ninja đã test với máy chủ giả lập, chưa nối vào phiên thật; bản dọc 9:16 mới test bằng x264 trên Linux; phím Alt/⌥ + số chưa thử trên bàn phím Mac thật.
- NDI, quay cửa sổ, nhận diện màn hình và thời tiết chưa thử trên máy thật (container build là Linux, không có Internet ra ngoài) — cần anh test và báo lỗi.

## Dev
Plugin Stream Deck (`streamdeck/`): `npm ci && npm run build && npx streamdeck pack com.haidangshow.mixer.sdPlugin`. Bộ nút dùng chung với `/deck` nằm ở `assets/deck/deck.js`; thêm/sửa nút xong chạy `npm run assets` (cần Playwright) để sinh lại manifest + ảnh. Thử với mixer đang chạy: `HDS_LINK="http://127.0.0.1:8090/?k=MÃ" npm test`.

```bash
cargo test --lib
cargo run --release
```
Thử khách mời không cần giao diện: `cargo run --release --example guest_probe -- <stream_id>` (in trạng thái, số khung hình, mức tiếng; lưu ảnh khung hình).

Có thể chỉ định FFmpeg bằng biến môi trường `HAIDANGSHOW_FFMPEG=/đường/dẫn/ffmpeg`.
