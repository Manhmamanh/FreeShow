# Haidangshow Mixer website

Live at https://haidangshow-mixer.web.app (Firebase Hosting, project `f88checklink-db`).

- Everything lives in `haidangshow-site/` on the branch `site/haidangshow` of this repository.
- Edit `src/page.html` (layout and copy) or `src/docs-src.html` (documentation chapters).
- `python3 src/build.py` writes `public/index.html`; images live in `public/img/`.
- Pushing to `site/haidangshow` deploys automatically (`.github/workflows/firebase-hosting.yml`);
  a pull request gets a preview link. The workflow needs the repository secret
  `FIREBASE_SERVICE_ACCOUNT` (a service account JSON key with the Firebase Hosting Admin role).
- The download section reads the newest .dmg date and sizes from the GitHub release
  `rust-mixer-latest` at page load, so a new build shows up without editing the page.
