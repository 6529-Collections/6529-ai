use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::*;

fn static_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("static")
}

fn text(path: &str) -> &'static str {
    std::str::from_utf8(asset(path).unwrap_or_else(|| panic!("{path} is not served")).bytes).expect("UTF-8")
}

/// Every served file that is text, by the path the browser asks for.
fn text_files() -> impl Iterator<Item = (String, &'static str)> {
    FILES
        .iter()
        .filter(|(p, _)| !p.ends_with(".woff2"))
        .map(|(p, bytes)| (format!("/{p}"), std::str::from_utf8(bytes).expect("UTF-8")))
}

/// The page's own modules: every served .js file but the validator's.
fn own_modules() -> impl Iterator<Item = (String, &'static str)> {
    text_files().filter(|(p, _)| p.ends_with(".js") && !p.starts_with("/assets/"))
}

/// Every file under `dir`, as a path relative to `static/` with `/`.
fn files_under(dir: &Path, out: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).expect("readable") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            files_under(&path, out);
        } else {
            let rel = path.strip_prefix(static_dir()).expect("under static/");
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}

#[test]
fn each_path_has_its_content_type() {
    let expected = [
        ("/", "text/html; charset=utf-8"),
        ("/index.html", "text/html; charset=utf-8"),
        ("/app.js", "text/javascript; charset=utf-8"),
        ("/ai.css", "text/css; charset=utf-8"),
        ("/icon.svg", "image/svg+xml"),
        ("/language-flags.svg", "image/svg+xml"),
        ("/locales/en-US.json", "application/json; charset=utf-8"),
        ("/assets/app.css", "text/css; charset=utf-8"),
        ("/assets/icons.js", "text/javascript; charset=utf-8"),
        ("/assets/fonts/Montserrat-Variable.woff2", "font/woff2"),
        ("/assets/fonts/OFL.txt", "text/plain; charset=utf-8"),
    ];
    for (path, content_type) in expected {
        let found = asset(path).unwrap_or_else(|| panic!("{path} is not served"));
        assert_eq!(found.content_type, content_type, "{path}");
        assert!(!found.bytes.is_empty(), "{path} is empty");
    }
    assert_eq!(asset("/"), asset("/index.html"));
    for (path, _) in FILES.iter() {
        assert!(content_type(path).is_some(), "{path} has no content type");
    }
}

#[test]
fn each_file_holds_what_its_type_says() {
    assert!(text("/index.html").starts_with("<!doctype html>"));
    assert!(text("/ai.css").contains("var(--"));
    assert!(text("/assets/app.css").contains(":root"));
    assert!(text("/icon.svg").starts_with("<svg "));
    for (path, body) in own_modules() {
        assert!(body.starts_with("// @ts-check\n"), "{path} doesn't start with // @ts-check");
    }
    for font in ["/assets/fonts/Montserrat-Variable.woff2", "/assets/fonts/SourceCodePro-Regular.woff2"] {
        assert!(asset(font).expect("served").bytes.starts_with(b"wOF2"), "{font}");
    }
}

#[test]
fn unknown_paths_return_none() {
    for path in [
        "",
        "index.html",
        "app.js",
        "/app.js/",
        "/APP.JS",
        "/app.js?v=1",
        "//app.js",
        "/../Cargo.toml",
        "/static/app.js",
        "/assets/../app.js",
        "/api-types.d.ts",
        "/src/lib.rs",
        "/favicon.ico",
        "/v1/models",
    ] {
        assert_eq!(asset(path), None, "{path:?}");
    }
}

#[test]
fn every_file_in_static_is_served() {
    let mut on_disk = Vec::new();
    files_under(&static_dir(), &mut on_disk);
    let served: BTreeSet<&str> = FILES.iter().map(|(p, _)| *p).collect();
    assert_eq!(served.len(), FILES.len(), "a file is in FILES twice");
    for file in &on_disk {
        // Type declarations are for the type check; no browser asks for them.
        if file.ends_with(".d.ts") {
            continue;
        }
        assert!(served.contains(file.as_str()), "static/{file} is not in FILES");
    }
    for file in served {
        assert!(on_disk.iter().any(|f| f == file), "FILES lists {file}, which static/ lacks");
    }
}

/// Each module path a JavaScript file imports, as written: `import ... from
/// "x"`, an import's last line `} from "x"`, `export ... from "x"` and
/// `import "x"`.
fn imports(js: &str) -> Vec<&str> {
    js.lines()
        .map(str::trim_start)
        .filter(|l| {
            l.starts_with("import ") || ((l.starts_with("export ") || l.starts_with("} ")) && l.contains(" from \""))
        })
        .filter_map(|l| {
            let rest = &l[l.find(" from \"").or_else(|| l.find("import \""))?..];
            let start = rest.find('"')? + 1;
            Some(&rest[start..start + rest[start..].find('"')?])
        })
        .collect()
}

/// `spec` as the browser resolves it from the module at `from`.
fn resolve(from: &str, spec: &str) -> String {
    assert!(spec.starts_with("./") || spec.starts_with("../"), "{from} imports {spec}, which isn't a relative path");
    let mut parts: Vec<&str> = from.split('/').collect();
    parts.pop();
    for piece in spec.split('/') {
        match piece {
            "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    parts.join("/")
}

#[test]
fn every_module_the_page_loads_is_served() {
    let html = text("/index.html");
    let mut queue: Vec<String> = Vec::new();
    for (at, _) in html.match_indices("<script") {
        let tag = &html[at..at + html[at..].find('>').expect("closed")];
        assert!(tag.contains("type=\"module\""), "a script that isn't a module: {tag}");
        let src = &tag[tag.find("src=\"").expect("a src") + 5..];
        queue.push(src[..src.find('"').expect("closed")].to_string());
    }
    assert_eq!(queue, ["/app.js"]);
    let mut seen = BTreeSet::new();
    while let Some(path) = queue.pop() {
        if !seen.insert(path.clone()) {
            continue;
        }
        let js = text(&path);
        for spec in imports(js) {
            let target = resolve(&path, spec);
            assert!(asset(&target).is_some(), "{path} imports {spec}, and {target} is not served");
            queue.push(target);
        }
    }
    // Every module of the page's own is loaded by some module.
    for (path, _) in own_modules() {
        assert!(seen.contains(&path), "{path} is served but nothing imports it");
    }
    assert!(seen.contains("/assets/icons.js"));
}

/// The values of every `src` and `href` attribute in `html`.
fn references(html: &str) -> Vec<&str> {
    let mut found = Vec::new();
    for attr in [" src=\"", " href=\""] {
        let mut rest = html;
        while let Some(start) = rest.find(attr) {
            rest = &rest[start + attr.len()..];
            let end = rest.find('"').expect("an attribute is closed");
            found.push(&rest[..end]);
            rest = &rest[end..];
        }
    }
    found
}

#[test]
fn index_refers_only_to_served_files() {
    let html = text("/index.html");
    // Unquoted or single-quoted attributes would slip past `references`.
    for attr in ["src=", "href="] {
        assert_eq!(html.matches(attr).count(), html.matches(&format!("{attr}\"")).count(), "{attr}");
    }
    let refs = references(html);
    for wanted in ["/app.js", "/ai.css", "/assets/app.css", "/icon.svg", "/assets/glyph-6529.svg"] {
        assert!(refs.contains(&wanted), "{wanted} not in {refs:?}");
    }
    for r in refs {
        // A link to a screen of this page.
        if r.starts_with('#') {
            continue;
        }
        assert!(r.starts_with('/') && !r.starts_with("//"), "{r} is not a path on this server");
        assert!(asset(r).is_some(), "index.html refers to {r}, which asset() doesn't serve");
    }
}

#[test]
fn stylesheets_load_only_the_served_fonts() {
    for (path, css) in text_files().filter(|(p, _)| p.ends_with(".css")) {
        assert!(!css.contains("@import"), "{path} imports a stylesheet");
        for (at, _) in css.match_indices("url(") {
            let rest = &css[at + 4..];
            let inner = rest[..rest.find(')').expect("closed")].trim_matches('"');
            assert!(inner.starts_with("/assets/fonts/") && asset(inner).is_some(), "{path} loads {inner}");
        }
    }
}

/// Every http or https URL in `text` whose host isn't this computer.
fn remote_urls(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    for scheme in ["http://", "https://"] {
        for (at, _) in text.match_indices(scheme) {
            let rest = &text[at + scheme.len()..];
            // The SVG namespace is a name, not an address: nothing fetches
            // it, and an SVG doesn't draw without it.
            if text[..at].ends_with('"') && rest.starts_with("www.w3.org/2000/svg\"") {
                continue;
            }
            // A template literal's address comes from the data it is
            // built from, such as the proxy the API names.
            if rest.starts_with("${") {
                continue;
            }
            let end = rest.find(|c: char| "/\"')`<>".contains(c) || c.is_whitespace()).unwrap_or(rest.len());
            let authority = &rest[..end];
            let host = match authority.find(']') {
                Some(close) if authority.starts_with('[') => &authority[..=close],
                _ => authority.split(':').next().unwrap_or(""),
            };
            if !["127.0.0.1", "[::1]", "localhost"].contains(&host) {
                found.push(&text[at..at + scheme.len() + end]);
            }
        }
    }
    found
}

#[test]
fn remote_urls_finds_other_hosts_only() {
    let remote = concat!("see ", "https:", "//example.com/a and ", "http:", "//10.0.0.1:80/b");
    assert_eq!(remote_urls(remote).len(), 2);
    let local = concat!("http:", "//127.0.0.1:8001/v1 ", "https:", "//[::1]:443/ ", "http:", "//localhost/");
    assert!(remote_urls(local).is_empty());
    assert!(remote_urls(concat!("xmlns=\"", "http:", "//www.w3.org/2000/svg\"")).is_empty());
    assert!(remote_urls(concat!("`", "http:", "//${user}@${proxy}`")).is_empty());
}

#[test]
fn no_file_points_at_another_host() {
    for (path, body) in text_files() {
        // The fonts' licenses name their authors' sites; nothing loads them.
        if path.ends_with(".txt") {
            continue;
        }
        assert_eq!(remote_urls(body), Vec::<&str>::new(), "{path}");
        assert!(!body.contains("src=\"//") && !body.contains("href=\"//"), "{path} has a scheme-relative URL");
    }
}

#[test]
fn page_has_a_strict_content_security_policy() {
    let html = text("/index.html");
    let marker = "http-equiv=\"Content-Security-Policy\" content=\"";
    let start = html.find(marker).expect("a CSP meta tag") + marker.len();
    let policy = &html[start..start + html[start..].find('"').expect("closed")];
    let directives: Vec<&str> = policy.split(';').map(str::trim).collect();
    for wanted in [
        "default-src 'none'",
        "script-src 'self'",
        "style-src 'self'",
        "font-src 'self'",
        "connect-src 'self'",
        "base-uri 'none'",
        "form-action 'none'",
        "object-src 'none'",
    ] {
        assert!(directives.contains(&wanted), "missing {wanted} in {policy}");
    }
    assert!(!policy.contains("unsafe") && !policy.contains('*') && !policy.contains("http"), "{policy}");
    // The policy covers only what comes after it.
    assert!(start < html.find("<script").expect("a script") && start < html.find("<link").expect("a link"));
}

#[test]
fn page_has_no_inline_script_style_or_handlers() {
    let html = text("/index.html");
    for (at, _) in html.match_indices("<script") {
        let close = at + html[at..].find('>').expect("closed tag");
        assert!(html[at..close].contains(" src=\""), "inline script at byte {at}");
        assert!(html[close + 1..].starts_with("</script>"), "inline script at byte {at}");
    }
    assert!(!html.contains("<style") && !html.contains(" style="));
    for (at, _) in html.match_indices(" on") {
        let name_len = html[at + 1..].chars().take_while(char::is_ascii_alphabetic).count();
        assert!(!html[at + 1 + name_len..].starts_with('='), "inline handler at byte {at}");
    }
    // As on the validator's page, no script sets a style attribute either.
    for (path, js) in own_modules() {
        assert!(!js.contains(".style.") && !js.contains("setAttribute(\"style\""), "{path} sets a style");
    }
}

#[test]
fn model_text_becomes_html_only_through_the_renderer() {
    let sinks = ["innerHTML", "outerHTML", "insertAdjacentHTML", "document.write", "eval(", "new Function"];
    let uses: Vec<String> = text_files()
        .filter(|(p, _)| p.ends_with(".js"))
        .flat_map(|(path, js)| {
            js.lines()
                .map(str::trim)
                .filter(|line| sinks.iter().any(|s| line.contains(s)))
                .map(move |line| format!("{path}: {line}"))
                .collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(uses, ["/page.js: node.innerHTML = renderMarkdown(text);"]);
}

/// Each quoted string that follows `prefix` in `text`.
fn quoted_after<'a>(text: &'a str, prefix: &str) -> Vec<&'a str> {
    text.match_indices(prefix)
        .map(|(at, _)| {
            let rest = &text[at + prefix.len()..];
            &rest[..rest.find('"').expect("closing quote")]
        })
        .collect()
}

/// The names of the icons a data file of icons defines: `  name: [`.
fn icon_names(js: &str) -> BTreeSet<&str> {
    js.lines()
        .filter_map(|l| {
            let l = l.strip_prefix("  ")?;
            let (name, rest) = l.split_once(':')?;
            (rest.trim_start().starts_with('[') && name.chars().all(|c| c.is_ascii_alphanumeric())).then_some(name)
        })
        .collect()
}

#[test]
fn every_element_and_icon_the_scripts_name_exists() {
    let html = text("/index.html");
    let mut ids = Vec::new();
    let mut icons = Vec::new();
    for (_, js) in own_modules() {
        ids.extend(quoted_after(js, "$(\"#"));
        icons.extend(quoted_after(js, "icon(\""));
    }
    icons.extend(quoted_after(html, "data-icon=\""));
    let page = text("/page.js");
    let views = page.lines().find(|l| l.contains("const VIEWS = [")).expect("the list of views");
    let views = &views[views.find('[').expect("[") + 1..views.find(']').expect("]")];
    let mut ids: Vec<String> = ids.into_iter().map(String::from).collect();
    for view in views.split(',').map(|v| v.trim().trim_matches('"')) {
        ids.push(format!("view-{view}"));
        ids.push(format!("tab-{view}"));
    }
    assert!(ids.len() > 40, "found only {ids:?}");
    for id in ids {
        assert!(html.contains(&format!("id=\"{id}\"")), "a module looks up #{id}, which index.html lacks");
    }
    let mut known = icon_names(text("/assets/icons.js"));
    known.extend(icon_names(text("/ai-icons.js")));
    assert!(known.contains("key") && known.contains("chat"), "{known:?}");
    assert!(icons.len() > 20, "found only {icons:?}");
    for name in icons {
        assert!(known.contains(name), "the icon {name} is in neither icons.js nor ai-icons.js");
    }
}

#[test]
fn page_is_titled_and_written_plainly() {
    assert!(text("/index.html").contains("<title>6529 AI</title>"));
    for (path, body) in text_files().filter(|(p, _)| !p.starts_with("/assets/")) {
        assert!(!body.contains('\u{2014}'), "{path} has an em dash");
    }
}

/// Checks a table of copies: each row's file has the SHA-256 the row
/// gives; an unchanged copy has its source's; a changed one says what
/// changed. Returns the files listed.
fn check_copies(root: &Path, table: &str) -> BTreeSet<String> {
    let mut listed = BTreeSet::new();
    for line in table.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
        let cols: Vec<&str> = line.split('\t').collect();
        assert_eq!(cols.len(), 7, "copied.tsv: {line}");
        let (file, commit, source, source_sha, sha, change) = (cols[0], cols[2], cols[3], cols[4], cols[5], cols[6]);
        assert_eq!(commit.len(), 40, "copied.tsv: {file}: the commit is a full SHA-1");
        assert!(!source.is_empty() && source_sha.len() == 64, "copied.tsv: {file}: the source and its SHA-256");
        let bytes = std::fs::read(root.join(file)).unwrap_or_else(|e| panic!("{file}: {e}"));
        let got: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            got, sha,
            "{file} differs from its row in copied.tsv. Say what changed in its row, with the new SHA-256, or change it \
             in the validator first and copy it again"
        );
        match change {
            "unchanged" => assert_eq!(source_sha, sha, "{file}: a copy marked unchanged has its source's SHA-256"),
            c => assert!(
                c.starts_with("modified: ") && c.len() > "modified: ".len() + 10,
                "{file}: a changed copy says \"modified: \" and what changed, not {c:?}"
            ),
        }
        listed.insert(file.to_string());
    }
    listed
}

#[test]
fn copied_files_are_recorded_and_unchanged_since() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let table = std::fs::read_to_string(root.join("copied.tsv")).expect("copied.tsv");
    let listed = check_copies(root, &table);
    let mut copied = Vec::new();
    files_under(&static_dir().join("assets"), &mut copied);
    for file in copied {
        assert!(listed.contains(&format!("static/{file}")), "static/{file} has no row in copied.tsv");
    }
    assert!(listed.contains("static/grant.js"), "static/grant.js has no row in copied.tsv");
}

#[test]
fn an_unrecorded_edit_is_caught() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let sha: String = Sha256::digest(std::fs::read(root.join("static/grant.js")).unwrap())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let row = |sha: &str, change: &str| {
        format!("static/grant.js\tr\t{}\ts\t{}\t{sha}\t{change}", "0".repeat(40), "1".repeat(64))
    };
    assert!(check_copies(root, &row(&sha, "modified: the purpose sentence")).contains("static/grant.js"));
    let edited = row(&"2".repeat(64), "modified: the purpose sentence");
    assert!(std::panic::catch_unwind(|| check_copies(root, &edited)).is_err(), "an edit the table doesn't record");
    let quiet = row(&sha, "unchanged");
    assert!(std::panic::catch_unwind(|| check_copies(root, &quiet)).is_err(), "a change said to be none");
}
