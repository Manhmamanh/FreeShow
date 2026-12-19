#!/usr/bin/env python3
"""Builds index.html from page.html: pulls the docs chapters out of the old page
(docs-src.html) and wraps each in a collapsible <details> with a one-line summary."""
import re, pathlib
here = pathlib.Path(__file__).parent
src = (here / 'docs-src.html').read_text()
page = (here / 'page.html').read_text()

SUM = {
    'd-cai-dat': 'Tải đúng bản, mở khoá app, cấp quyền, phần mềm nên cài thêm',
    'd-man-hinh': 'Preview, Program, cột chuyển cảnh, thanh trạng thái',
    'd-nguon': 'Camera, màn hình, file, Office, website, NDI, SRT',
    'd-chuyen-canh': '9 kiểu chuyển cảnh, T\u2011bar, FTB, khoá Program',
    'd-pip': '4 ô PiP, 5 bố cục, khung người',
    'd-am-thanh': 'Fader, Bus A–G, mix-minus, Gate, EQ, Compressor, PFL',
    'd-lop-phu': '18 mẫu tên khách, tỷ số, giờ âm lịch, chữ chạy, template',
    'd-ty-so': 'Luật tính điểm của 7 môn',
    'd-tuong-tac': 'Bình luận, bình chọn, bốc thăm, màn hình chờ, macro, SLATE',
    'd-khach-moi': 'Mời khách bằng QR; lấy người từ Zoom, Teams, Meet',
    'd-ghi-hinh': 'REC, ISO, bản dọc 9:16, Instant Replay, Preset',
    'd-livestream': 'YouTube, Facebook, TikTok, RTMP và OBS',
    'd-xuat-hinh': 'Màn hình chiếu, MultiView, camera ảo, hiệu năng',
    'd-trinh-chieu': 'Laser, bút vẽ, tiêu điểm, bàn diễn giả, vẽ iPad',
    'd-dieu-khien': '6 trang trên điện thoại, Stream Deck, Companion, PTZ, MIDI',
    'd-api': 'Lệnh HTTP cho Companion và phần mềm khác',
    'd-phim-tat': 'Toàn bộ phím tắt',
    'd-gioi-han': 'Những phần chưa thử trên thiết bị thật',
}
out = []
for m in re.finditer(r'<article class="doc" id="([^"]+)"><h3>(.*?)</h3>(.*?)</article>', src, re.S):
    i, title, body = m.groups()
    out.append(f'<details class="doc" id="{i}"><summary><span class="st">{title}</span><span class="ss">{SUM[i]}</span></summary><div class="db">{body.strip()}</div></details>')
assert len(out) == len(SUM), len(out)
(here.parent / 'public' / 'index.html').write_text(page.replace('{{DOCS}}', '\n'.join(out)))
print('docs', len(out))
