// the property inspector uses the same button catalogue as the plugin and the /deck page
import { copyFileSync } from "node:fs";
copyFileSync(new URL("../../assets/deck/deck.js", import.meta.url), new URL("../com.haidangshow.mixer.sdPlugin/ui/deck.js", import.meta.url));
