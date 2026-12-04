//! `6529-ai-cli open`: a fresh one-time sign-in link to the running
//! service's page, printed and opened in the default browser.
//!
//! The link comes from `POST /ai/v1/session/login-url`, asked with the
//! owner token of `run/api.json`, after the identity check. The link the
//! service answers must point at the address that file names, so a stray
//! file cannot send the browser elsewhere.
//!
//! Copied from the 6529 validator (Apache-2.0) and changed for 6529 AI.
//! `crates/ai-keys/copied.tsv` names the source file and commit, and what
//! changed.

/// The link must be `<the API's own address>/login?token=<hex or base64url>`:
/// nothing else is opened in a browser.
pub fn check_link(api_url: &str, link: &str) -> Result<(), String> {
    let prefix = format!("{}/login?token=", api_url.trim_end_matches('/'));
    let token = link
        .strip_prefix(&prefix)
        .ok_or_else(|| format!("the service's link {link:?} is not on its own address {api_url}: not opened"))?;
    if token.is_empty() || !token.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return Err(format!("the service's link {link:?} has an unexpected token: not opened"));
    }
    Ok(())
}

/// Opens `url` in the default browser.
pub fn open_browser(url: &str) -> bool {
    let status = if cfg!(windows) {
        std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", url]).status()
    } else if cfg!(target_os = "macos") {
        std::process::Command::new("open").arg(url).status()
    } else {
        std::process::Command::new("xdg-open").arg(url).status()
    };
    status.is_ok_and(|s| s.success())
}

/// What `open` prints: the link, then where the page is and what the link
/// allows. `opened` is whether a browser took it.
pub fn words(link: &str, opened: Option<bool>) -> String {
    let page = link.split("/login?").next().unwrap_or(link);
    let mut out = format!("{link}\n");
    out.push_str(&format!("The page is at {page}. This one-time link works once, within 24 hours.\n"));
    out.push_str(match opened {
        Some(true) => "Opened it in your browser, signed in.\n",
        Some(false) => "No browser could be opened here: open the link above in the browser you use.\n",
        None => "Open it in the browser you use, on this computer.\n",
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_elsewhere_or_with_an_odd_token_is_never_opened() {
        let api = "http://127.0.0.1:27183";
        assert!(check_link(api, "http://127.0.0.1:27183/login?token=ab12_-Z").is_ok());
        for bad in [
            "http://127.0.0.1:27184/login?token=ab",
            "https://127.0.0.1:27183/login?token=ab",
            "http://evil.example/login?token=ab",
            "http://127.0.0.1:27183/login?token=",
            "http://127.0.0.1:27183/login?token=ab&next=http://evil.example",
            "http://127.0.0.1:27183.evil.example/login?token=ab",
            "javascript:alert(1)",
        ] {
            assert!(check_link(api, bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_words_name_the_link_and_the_page() {
        let t = words("http://127.0.0.1:40001/login?token=ab", Some(true));
        assert!(t.starts_with("http://127.0.0.1:40001/login?token=ab\n"), "{t}");
        assert!(t.contains("The page is at http://127.0.0.1:40001."), "{t}");
        assert!(words("http://127.0.0.1:40001/login?token=ab", None).contains("Open it in the browser"));
    }
}
