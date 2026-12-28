//! The page: chat, images and speech, and the Provider and Keys screens,
//! built into the binary.
//!
//! The files in `static/` are plain HTML, CSS and JavaScript modules with
//! no build step, so what is in git is exactly what the browser runs, and
//! the page works offline on a loopback address. Each file is served at its
//! path under `static/`: `static/app.js` at `/app.js`. `static/assets/`
//! holds the 6529 validator's stylesheet, fonts, icons and glyph, copied
//! unchanged, and `static/grant.js` is the validator's signing flow,
//! changed for 6529 AI; `copied.tsv` records each one's source, SHA-256
//! and changes.
//!
//! The JavaScript has its own tests, run with Node:
//! `node --test "crates/ai-web/js-tests/*.test.js"`, and a type check:
//! `npx -y -p typescript@6.0.3 tsc -p crates/ai-web/tsconfig.json`.

/// A static file of the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Asset {
    pub bytes: &'static [u8],
    pub content_type: &'static str,
}

/// Each file's path under `static/`, and its bytes.
macro_rules! files {
    ($($path:literal),* $(,)?) => {
        [$(($path, include_bytes!(concat!("../static/", $path)) as &[u8])),*]
    };
}

/// Every file of the page. A file served at `/x` is `static/x`.
static FILES: [(&str, &[u8]); 130] = files![
    "index.html",
    "icon.svg",
    "ai.css",
    "app.js",
    "account.js",
    "ai-icons.js",
    "api.js",
    "chat.js",
    "first-run.js",
    "format.js",
    "grant.js",
    "guest-words.js",
    "image.js",
    "ipfs-words.js",
    "key.js",
    "keys.js",
    "lora-words.js",
    "language-flags.svg",
    "language.js",
    "languages.js",
    "locales/af-ZA.json",
    "locales/ar.json",
    "locales/as-IN.json",
    "locales/az-Latn-AZ.json",
    "locales/bg-BG.json",
    "locales/bn-BD.json",
    "locales/bs-Latn-BA.json",
    "locales/ca-ES.json",
    "locales/cs-CZ.json",
    "locales/cy-GB.json",
    "locales/da-DK.json",
    "locales/de-DE.json",
    "locales/el-GR.json",
    "locales/en-GB.json",
    "locales/en-US.json",
    "locales/es-ES.json",
    "locales/et-EE.json",
    "locales/eu-ES.json",
    "locales/fa-IR.json",
    "locales/fi-FI.json",
    "locales/fil-PH.json",
    "locales/fr-FR.json",
    "locales/gl-ES.json",
    "locales/gu-IN.json",
    "locales/he-IL.json",
    "locales/hi-IN.json",
    "locales/hr-HR.json",
    "locales/hu-HU.json",
    "locales/hy-AM.json",
    "locales/id-ID.json",
    "locales/is-IS.json",
    "locales/it-IT.json",
    "locales/ja-JP.json",
    "locales/jv-ID.json",
    "locales/ka-GE.json",
    "locales/kk-Cyrl-KZ.json",
    "locales/kn-IN.json",
    "locales/ko-KR.json",
    "locales/ky-KG.json",
    "locales/lo-LA.json",
    "locales/lt-LT.json",
    "locales/lv-LV.json",
    "locales/mk-MK.json",
    "locales/ml-IN.json",
    "locales/mn-Cyrl-MN.json",
    "locales/mr-IN.json",
    "locales/ms-MY.json",
    "locales/mt-MT.json",
    "locales/my-MM.json",
    "locales/nb-NO.json",
    "locales/ne-NP.json",
    "locales/nl-NL.json",
    "locales/or-IN.json",
    "locales/pa-Guru-IN.json",
    "locales/pl-PL.json",
    "locales/pt-BR.json",
    "locales/ro-RO.json",
    "locales/ru-RU.json",
    "locales/si-LK.json",
    "locales/sk-SK.json",
    "locales/sl-SI.json",
    "locales/sq-AL.json",
    "locales/sr-Cyrl-RS.json",
    "locales/sv-SE.json",
    "locales/sw-KE.json",
    "locales/ta-IN.json",
    "locales/te-IN.json",
    "locales/th-TH.json",
    "locales/tr-TR.json",
    "locales/uk-UA.json",
    "locales/ur-PK.json",
    "locales/uz-Latn-UZ.json",
    "locales/vi-VN.json",
    "locales/zh-Hans.json",
    "locales/zh-Hant.json",
    "locales/zu-ZA.json",
    "loras.js",
    "markdown.js",
    "mcp.js",
    "mcp-settings.js",
    "models.js",
    "page.js",
    "poll.js",
    "provider.js",
    "provider-egress.js",
    "provider-ipfs.js",
    "provider-network.js",
    "provider-chain.js",
    "provider-champions.js",
    "provider-registry.js",
    "provider-remote.js",
    "provider-sessions.js",
    "provider-start.js",
    "read-aloud.js",
    "speech.js",
    "stream.js",
    "tools.js",
    "tools-settings.js",
    "ui.js",
    "update.js",
    "update-view.js",
    "upstream-words.js",
    "upstreams.js",
    // The validator's, unchanged (copied.tsv).
    "assets/app.css",
    "assets/icons.js",
    "assets/glyph-6529.svg",
    "assets/fonts/Montserrat-Variable.woff2",
    "assets/fonts/SourceCodePro-Regular.woff2",
    // The fonts' licenses, served beside them.
    "assets/fonts/OFL.txt",
    "assets/fonts/SourceCodePro-OFL.txt",
];

/// The content type for a file, by its extension.
fn content_type(path: &str) -> Option<&'static str> {
    let ext = path.rsplit_once('.').map(|(_, e)| e)?;
    Some(match ext {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "woff2" => "font/woff2",
        "txt" => "text/plain; charset=utf-8",
        _ => return None,
    })
}

/// The file served at `path`, such as "/" or "/app.js", or None.
pub fn asset(path: &str) -> Option<Asset> {
    let path = if path == "/" { "/index.html" } else { path };
    let file = path.strip_prefix('/')?;
    FILES
        .iter()
        .find(|(p, _)| *p == file)
        .and_then(|&(p, bytes)| content_type(p).map(|content_type| Asset { bytes, content_type }))
}

#[cfg(test)]
mod tests;
