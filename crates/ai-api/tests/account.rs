//! The page's sign-in and the account routes, over HTTP on loopback: a
//! one-time link opens a session once; the session, in its header, stands
//! for the owner and a cookie never does; a change needs the session's CSRF
//! token and the page's Origin; and an authorization is drafted, signed by
//! a test wallet, checked and kept.

use std::path::PathBuf;
use std::sync::Arc;

use ai_api::{serve_gateway, serve_local, ApiState, Mode, Offers, Running};
use ai_engines::{Engines, SupervisorOptions};
use ai_keys::hex::{decode_fixed, encode0x};
use ai_keys::keccak256;
use ai_store::Store;
use reqwest::header::{AUTHORIZATION, CACHE_CONTROL, COOKIE, LOCATION, ORIGIN, SET_COOKIE};
use serde_json::{json, Value};

const OWNER: &str = "owner-token-for-account-tests";

struct Env {
    base: String,
    port: u16,
    state: Arc<ApiState>,
    client: reqwest::Client,
    data: Option<PathBuf>,
    _running: Running,
}

impl Drop for Env {
    fn drop(&mut self) {
        if let Some(d) = &self.data {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}

async fn setup(tag: &str, with_data: bool) -> Env {
    let data = with_data.then(|| {
        let d = std::env::temp_dir().join(format!("ai-api-account-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    });
    let engines = Engines::new(SupervisorOptions::default()).unwrap();
    let store = Arc::new(Store::open_in_memory().unwrap());
    let state = ApiState::with_offers(engines, store, OWNER.into(), Mode::Local, Offers::new(), data.clone()).unwrap();
    let running = serve_local(state.clone(), 0).await.unwrap();
    // No redirects: the tests read the sign-in's own answer.
    let client = reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).build().unwrap();
    Env {
        base: format!("http://127.0.0.1:{}", running.port),
        port: running.port,
        state,
        client,
        data,
        _running: running,
    }
}

/// The token a sign-in link's redirect puts after `#signin=`.
fn token_of(r: &reqwest::Response) -> Option<String> {
    let at = r.headers().get(LOCATION)?.to_str().ok()?;
    at.strip_prefix("/#signin=").map(str::to_string)
}

/// `Authorization: Session <id>`.
fn session_header(id: &str) -> String {
    format!("Session {id}")
}

impl Env {
    fn link(&self) -> String {
        ai_api::new_login_url(&self.state, self.port)
    }

    /// Sends a link's token as the page does: `(status, answer)`.
    async fn use_token(&self, token: &str, origin: Option<&str>) -> (u16, Value) {
        let mut rb = self.client.post(format!("{}/ai/v1/session/login", self.base)).json(&json!({"token": token}));
        if let Some(o) = origin {
            rb = rb.header(ORIGIN, o);
        }
        let r = rb.send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }

    /// Signs in with a fresh link, as the page does: the session's id and
    /// its CSRF token.
    async fn sign_in(&self) -> (String, String) {
        let r = self.client.get(self.link()).send().await.unwrap();
        assert_eq!(r.status(), 303);
        let token = token_of(&r).expect("the link's token, for the page");
        let (status, s) = self.use_token(&token, Some(&self.origin())).await;
        assert_eq!(status, 200, "{s}");
        (s["session"].as_str().unwrap().to_string(), s["csrf"].as_str().unwrap().to_string())
    }

    fn origin(&self) -> String {
        self.base.clone()
    }

    async fn post_as(&self, session: &str, csrf: &str, path: &str, body: Value) -> (u16, Value) {
        let r = self
            .client
            .post(format!("{}{path}", self.base))
            .header(AUTHORIZATION, session_header(session))
            .header("x-csrf-token", csrf)
            .header(ORIGIN, self.origin())
            .json(&body)
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }

    /// A GET with the session, or with nothing when `session` is empty.
    async fn get_as(&self, session: &str, path: &str) -> (u16, Value) {
        let mut rb = self.client.get(format!("{}{path}", self.base));
        if !session.is_empty() {
            rb = rb.header(AUTHORIZATION, session_header(session));
        }
        let r = rb.send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }

    /// A GET with only a `Cookie` header.
    async fn get_with_cookie(&self, cookie: &str, path: &str) -> (u16, Value) {
        let r = self.client.get(format!("{}{path}", self.base)).header(COOKIE, cookie).send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }
}

/// The service started again on `env`'s data folder, as after a restart.
/// It doesn't own the folder: `env` removes it.
async fn restart(env: &Env) -> Env {
    let engines = Engines::new(SupervisorOptions::default()).unwrap();
    let store = Arc::new(Store::open_in_memory().unwrap());
    let state =
        ApiState::with_offers(engines, store, OWNER.into(), Mode::Local, Offers::new(), env.data.clone()).unwrap();
    let running = serve_local(state.clone(), 0).await.unwrap();
    Env {
        base: format!("http://127.0.0.1:{}", running.port),
        port: running.port,
        state,
        client: env.client.clone(),
        data: None,
        _running: running,
    }
}

/// The sign-in dialog says a sign-in lasts 7 days or until you sign out.
/// A restart used to end it, since sessions lived in memory only.
#[tokio::test]
async fn a_sign_in_outlasts_a_restart_and_sign_out_ends_it() {
    let env = setup("restart", true).await;
    let (session, csrf) = env.sign_in().await;
    let kept = env.data.as_ref().unwrap().join("ui").join("sessions.json");
    let text = std::fs::read_to_string(&kept).unwrap();
    assert!(!text.contains(&session), "the file holds the session's id");

    // The tests listen on a new port each time; the session names none.
    let second = restart(&env).await;
    let (status, s) = second.get_as(&session, "/ai/v1/session").await;
    assert_eq!(status, 200);
    assert_eq!(s["authenticated"], true, "{s}");
    assert_eq!(s["csrf"], csrf.as_str(), "the same CSRF token, so an open page keeps working");
    // A change with the session's CSRF token passes, as before the restart.
    let (status, link) = second.post_as(&session, &csrf, "/ai/v1/session/login-url", json!({})).await;
    assert_eq!(status, 200, "{link}");
    let (status, _) = second.post_as(&session, &csrf, "/ai/v1/session/logout", json!({})).await;
    assert_eq!(status, 200);

    let third = restart(&env).await;
    let (status, s) = third.get_as(&session, "/ai/v1/session").await;
    assert_eq!(status, 200);
    assert_eq!(s["authenticated"], false, "signed out before the restart: {s}");
}

#[tokio::test]
async fn a_sign_in_link_works_once_and_its_session_stands_for_the_owner() {
    let env = setup("once", false).await;
    let link = env.link();
    assert!(link.starts_with(&format!("{}/login?token=", env.base)), "{link}");
    let first = env.client.get(&link).send().await.unwrap();
    assert_eq!(first.status(), 303);
    let token = token_of(&first).expect("back to the page, with the token after #");
    assert_eq!(format!("{}/login?token={token}", env.base), link);
    assert_eq!(first.headers()[CACHE_CONTROL], "no-store");
    // The browser drops the cookie earlier releases signed in with.
    let set = first.headers()[SET_COOKIE].to_str().unwrap().to_string();
    assert!(set.starts_with(&format!("ai6529_session_{}=;", env.port)), "{set}");
    assert!(set.contains("Max-Age=0"), "{set}");

    // Following the link uses nothing: the page does.
    let again = env.client.get(&link).send().await.unwrap();
    assert_eq!(token_of(&again).as_deref(), Some(token.as_str()));
    let (status, s) = env.use_token(&token, Some(&env.origin())).await;
    assert_eq!(status, 200, "{s}");
    let session = s["session"].as_str().unwrap().to_string();
    assert_eq!(session.len(), 64);
    assert_eq!(s["csrf"].as_str().unwrap().len(), 64);
    let (status, e) = env.use_token(&token, Some(&env.origin())).await;
    assert_eq!((status, e["error"]["code"].clone()), (403, json!("login_refused")), "a link works once");
    let used = env.client.get(&link).send().await.unwrap();
    assert_eq!(used.headers()[LOCATION], "/?login=refused");
    let wrong = env.client.get(format!("{}/login?token=nope", env.base)).send().await.unwrap();
    assert_eq!(wrong.headers()[LOCATION], "/?login=refused");

    // The session reads what the owner token reads, on /ai/ and on /v1.
    let (status, s) = env.get_as(&session, "/ai/v1/session").await;
    assert_eq!(status, 200);
    assert_eq!(s["authenticated"], true);
    assert_eq!(s["csrf"].as_str().unwrap().len(), 64);
    assert_eq!(env.get_as(&session, "/ai/v1/keys").await.0, 200);
    assert_eq!(env.get_as(&session, "/v1/models").await.0, 200);
    // Without it, or with a made-up one, nothing.
    let (status, s) = env.get_as("", "/ai/v1/session").await;
    assert_eq!((status, s["authenticated"].clone(), s["csrf"].clone()), (200, json!(false), Value::Null));
    let (status, e) = env.get_as(&"0".repeat(64), "/ai/v1/keys").await;
    assert_eq!(status, 401);
    assert!(e["error"]["message"].as_str().unwrap().contains("6529-ai-cli open"), "{e}");
}

/// A browser sends a host's cookies to every port of it, so a cookie that
/// held the session would reach any other web service on this computer's
/// loopback. The session counts only in its header.
#[tokio::test]
async fn a_cookie_never_signs_in() {
    let env = setup("cookie", false).await;
    let (session, csrf) = env.sign_in().await;
    for cookie in [format!("ai6529_session_{}={session}", env.port), format!("session={session}")] {
        let (status, s) = env.get_with_cookie(&cookie, "/ai/v1/session").await;
        assert_eq!((status, s["authenticated"].clone(), s["csrf"].clone()), (200, json!(false), Value::Null));
        assert_eq!(env.get_with_cookie(&cookie, "/ai/v1/keys").await.0, 401, "{cookie}");
        assert_eq!(env.get_with_cookie(&cookie, "/v1/models").await.0, 401, "{cookie}");
        let r = env
            .client
            .post(format!("{}/ai/v1/keys", env.base))
            .header(COOKIE, &cookie)
            .header("x-csrf-token", &csrf)
            .header(ORIGIN, env.origin())
            .json(&json!({"name": "an app"}))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 401, "{cookie}");
    }
    // The session in a Bearer header is no key either.
    let r = env.client.get(format!("{}/ai/v1/keys", env.base)).bearer_auth(&session).send().await.unwrap();
    assert_eq!(r.status(), 401);
    assert_eq!(env.get_as(&session, "/ai/v1/keys").await.0, 200, "in its own header it signs in");
    // The page itself tells the browser to drop the cookie earlier
    // releases set, so it stops going to other ports.
    let page = env.client.get(format!("{}/", env.base)).send().await.unwrap();
    assert_eq!(page.status(), 200);
    let set = page.headers()[SET_COOKIE].to_str().unwrap().to_string();
    assert!(set.starts_with(&format!("ai6529_session_{}=;", env.port)) && set.contains("Max-Age=0"), "{set}");
    let script = env.client.get(format!("{}/app.js", env.base)).send().await.unwrap();
    assert!(script.headers().get(SET_COOKIE).is_none(), "the page alone does");
}

/// Only the page itself may use a link's token: another site's page, or a
/// request with no Origin, gets nothing, and the token stays unused.
#[tokio::test]
async fn a_token_is_used_only_from_the_pages_own_origin() {
    let env = setup("token-origin", false).await;
    let r = env.client.get(env.link()).send().await.unwrap();
    let token = token_of(&r).unwrap();
    for origin in [None, Some("https://evil.example"), Some("http://127.0.0.1:1")] {
        let (status, e) = env.use_token(&token, origin).await;
        assert_eq!((status, e["error"]["code"].clone()), (403, json!("csrf")), "{origin:?}");
    }
    let (status, s) = env.use_token(&token, Some(&env.origin())).await;
    assert_eq!(status, 200, "still unused: {s}");
    // Only POST, and a body that is the token.
    let r = env.client.get(format!("{}/ai/v1/session/login", env.base)).send().await.unwrap();
    assert_eq!(r.status(), 405);
    let r = env
        .client
        .post(format!("{}/ai/v1/session/login", env.base))
        .header(ORIGIN, env.origin())
        .body("token")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 400);
}

#[tokio::test]
async fn the_session_says_whether_the_page_shows_the_network_and_its_routes_answer_either_way() {
    let env = setup("in-page", true).await;
    let (session, _) = env.sign_in().await;
    // Shown unless the service says otherwise, signed in or not.
    assert_eq!(env.get_as(&session, "/ai/v1/session").await.1["network"], true);
    assert_eq!(env.get_as("", "/ai/v1/session").await.1["network"], true);
    env.state.set_network_in_page(false);
    let (status, s) = env.get_as(&session, "/ai/v1/session").await;
    assert_eq!((status, s["authenticated"].clone(), s["network"].clone()), (200, json!(true), json!(false)));
    assert_eq!(env.get_as("", "/ai/v1/session").await.1["network"], false);
    // Hidden from the page only: the network's and the account's routes answer.
    let (status, n) = env.get_as(&session, "/ai/v1/network").await;
    assert_eq!((status, n["enabled"].clone()), (200, json!(false)));
    assert_eq!(env.get_as(&session, "/ai/v1/account").await.0, 200);
}

#[tokio::test]
async fn a_link_followed_from_another_site_is_never_tried() {
    let env = setup("cross", false).await;
    let link = env.link();
    let r = env.client.get(&link).header("sec-fetch-site", "cross-site").send().await.unwrap();
    assert_eq!(r.status(), 303);
    assert_eq!(r.headers()[LOCATION], "/?login=elsewhere");
    // Not used up: the owner's own visit still signs in.
    let r = env.client.get(&link).header("sec-fetch-site", "none").send().await.unwrap();
    let token = token_of(&r).expect("the owner's own visit");
    assert_eq!(env.use_token(&token, Some(&env.origin())).await.0, 200);
    // Only GET: a form posted to it does nothing.
    let r = env.client.post(env.link()).send().await.unwrap();
    assert_eq!(r.status(), 405);
}

#[tokio::test]
async fn a_change_with_the_session_needs_its_csrf_token_and_the_pages_origin() {
    let env = setup("csrf", false).await;
    let (session, csrf) = env.sign_in().await;
    let url = format!("{}/ai/v1/keys", env.base);
    let body = json!({"name": "an app"});
    let send = |csrf: Option<&str>, origin: Option<&str>| {
        let mut rb = env.client.post(&url).header(AUTHORIZATION, session_header(&session)).json(&body);
        if let Some(c) = csrf {
            rb = rb.header("x-csrf-token", c);
        }
        if let Some(o) = origin {
            rb = rb.header(ORIGIN, o);
        }
        rb.send()
    };
    let origin = env.origin();
    assert_eq!(send(None, Some(&origin)).await.unwrap().status(), 403, "no CSRF token");
    assert_eq!(send(Some(&"0".repeat(64)), Some(&origin)).await.unwrap().status(), 403, "another token");
    assert_eq!(send(Some(&csrf), None).await.unwrap().status(), 403, "no Origin");
    assert_eq!(send(Some(&csrf), Some("https://evil.example")).await.unwrap().status(), 403, "another site");
    assert_eq!(send(Some(&csrf), Some(&origin)).await.unwrap().status(), 201, "the page itself");
    // The model API takes the session the same way.
    let chat = env
        .client
        .post(format!("{}/v1/chat/completions", env.base))
        .header(AUTHORIZATION, session_header(&session))
        .header(ORIGIN, &origin)
        .json(&json!({"model": "none", "messages": []}))
        .send()
        .await
        .unwrap();
    assert_eq!(chat.status(), 403, "a chat request with the session and no CSRF token");
    // The owner token in a header needs neither, and keys keep working.
    let r = env.client.post(&url).bearer_auth(OWNER).json(&body).send().await.unwrap();
    assert_eq!(r.status(), 201);
}

#[tokio::test]
async fn the_command_line_gets_a_fresh_link_and_sign_out_ends_the_session() {
    let env = setup("cli", false).await;
    let r: Value = env
        .client
        .post(format!("{}/ai/v1/session/login-url", env.base))
        .bearer_auth(OWNER)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let link = r["url"].as_str().unwrap();
    assert!(link.starts_with(&format!("{}/login?token=", env.base)), "{link}");
    let first = env.client.get(link).send().await.unwrap();
    let token = token_of(&first).expect("the link signs in");
    let (status, s) = env.use_token(&token, Some(&env.origin())).await;
    assert_eq!(status, 200);
    let session = s["session"].as_str().unwrap().to_string();
    // A key that isn't the owner's gets no link.
    let r = env
        .client
        .post(format!("{}/ai/v1/session/login-url", env.base))
        .bearer_auth("6529ai_nope")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    // Sign out.
    let (status, _) = env.post_as(&session, s["csrf"].as_str().unwrap(), "/ai/v1/session/logout", json!({})).await;
    assert_eq!(status, 200);
    assert_eq!(env.get_as(&session, "/ai/v1/keys").await.0, 401);
}

#[tokio::test]
async fn the_gateway_has_no_sign_in() {
    let env = setup("gateway", false).await;
    let gw = serve_gateway(env.state.clone(), "127.0.0.1:0".parse().unwrap()).await.unwrap();
    let base = format!("http://127.0.0.1:{}", gw.port);
    let link = env.link().replace(&env.base, &base);
    assert_eq!(env.client.get(&link).send().await.unwrap().status(), 404);
    let r = env.client.post(format!("{base}/ai/v1/session/login")).json(&json!({"token": "x"})).send().await.unwrap();
    assert_eq!(r.status(), 404);
    // A session from the local page is no key on the gateway.
    let (session, _) = env.sign_in().await;
    let r = env
        .client
        .get(format!("{base}/v1/models"))
        .header(AUTHORIZATION, session_header(&session))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    gw.stop().await;
}

/// EIP-712's example signer, whose secret, `keccak256("cow")`, is public.
fn wallet() -> ([u8; 32], String) {
    let secret = keccak256(b"cow");
    (secret, ai_keys::eip712::address_of_secret(&secret).unwrap().to_string())
}

fn sign(secret: &[u8; 32], digest: &str) -> String {
    encode0x(&ai_keys::eip712::sign(secret, &decode_fixed::<32>(digest).unwrap()).unwrap())
}

#[tokio::test]
async fn an_authorization_is_drafted_signed_checked_and_kept() {
    let env = setup("authorize", true).await;
    let data = env.data.clone().unwrap();
    let (session, csrf) = env.sign_in().await;
    let (secret, account) = wallet();

    // The serving key is made the first time the account is read.
    assert!(!data.join("keys").join("serving.key").exists());
    let (status, a) = env.get_as(&session, "/ai/v1/account").await;
    assert_eq!(status, 200, "{a}");
    assert!(data.join("keys").join("serving.key").exists());
    let mine = a["servingKey"].as_str().unwrap().to_string();
    assert_eq!(mine.len(), 66);
    assert_eq!(
        (a["linked"].clone(), a["authorization"].clone(), a["published"].clone()),
        (json!(false), Value::Null, json!(false))
    );
    assert_eq!(a["domain"]["name"], "6529 AI");
    // With no network running and none configured, drafts are for the
    // network a config gets when it names none.
    let default = ai_net::NetworkId::new(ai_net::DEFAULT_NETWORK).unwrap();
    assert_eq!(a["network"], json!({"name": ai_net::DEFAULT_NETWORK, "id": encode0x(default.id())}));
    assert_eq!(a["maxKeys"], 64);
    assert_eq!(env.get_as(&session, "/ai/v1/account").await.1["servingKey"], mine.as_str(), "the same key");
    assert_eq!(env.get_as(&session, "/ai/v1/account/authorization").await.0, 404);

    // Draft: this computer's key.
    let (status, d) =
        env.post_as(&session, &csrf, "/ai/v1/account/draft", json!({"account": account, "keys": [mine]})).await;
    assert_eq!(status, 200, "{d}");
    assert_eq!(d["authVersion"], 1);
    let typed: Value = serde_json::from_str(d["typedData"].as_str().unwrap()).unwrap();
    assert_eq!(typed["primaryType"], "ServingGrant");
    assert_eq!(typed["message"]["account"], account.as_str());
    assert_eq!(typed["message"]["networkId"], encode0x(default.id()));
    assert_eq!(d["network"]["name"], ai_net::DEFAULT_NETWORK);
    assert_eq!(typed["message"]["keys"][0]["pubkey"], mine.as_str());
    let digest = d["digest"].as_str().unwrap().to_string();

    // Signed by another wallet: refused, and named; nothing kept.
    let other = sign(&keccak256(b"another wallet"), &digest);
    let (status, e) = env
        .post_as(
            &session,
            &csrf,
            "/ai/v1/account/authorization",
            json!({"account": account, "authVersion": 1, "signature": other}),
        )
        .await;
    assert_eq!(status, 400, "{e}");
    assert!(e["error"]["message"].as_str().unwrap().contains(&format!("not by {account}")), "{e}");
    assert_eq!(env.get_as(&session, "/ai/v1/account").await.1["linked"], false);

    // Signed by the account: kept.
    let sig = sign(&secret, &digest);
    let (status, kept) = env
        .post_as(
            &session,
            &csrf,
            "/ai/v1/account/authorization",
            json!({"account": account, "authVersion": 1, "signature": sig}),
        )
        .await;
    assert_eq!(status, 200, "{kept}");
    assert_eq!(kept["grantHash"], digest.as_str());
    assert_eq!(kept["published"], false);
    assert_eq!(kept["keys"][0]["local"], true);
    let (_, a) = env.get_as(&session, "/ai/v1/account").await;
    assert_eq!(a["linked"], true);
    assert_eq!(a["authorization"]["account"], account.as_str());
    assert_eq!(a["authorization"]["forThisNetwork"], true);
    assert_eq!(a["authorization"]["networkId"], encode0x(default.id()));
    let (status, whole) = env.get_as(&session, "/ai/v1/account/authorization").await;
    assert_eq!(status, 200);
    assert_eq!(whole["state"], "SIGNED");
    assert_eq!(whole["signature"], sig.as_str());
    assert_eq!(whole["published"], false);
    assert_eq!(whole["keys"][0]["pop"].as_str().unwrap().len(), 130);
    assert!(data.join("account").join(format!("{account}-1.json")).exists());

    // Another computer joins by its code; the draft lists both.
    let laptop = ai_keys::serving::ServingKey::from_secret(keccak256(b"a laptop"));
    let code = serde_json::to_string(&ai_keys::grant::join_code(
        &laptop,
        &ai_keys::provisional::registry_domain(),
        default.id(),
        &ai_keys::Address::parse(&account).unwrap(),
    ))
    .unwrap();
    let (status, d2) =
        env.post_as(&session, &csrf, "/ai/v1/account/draft", json!({"account": account, "keys": [mine, code]})).await;
    assert_eq!(status, 200, "{d2}");
    assert_eq!(d2["authVersion"], 2);
    assert_eq!(d2["keys"][1]["local"], false);
    // Stop every key.
    let (status, d3) =
        env.post_as(&session, &csrf, "/ai/v1/account/draft", json!({"account": account, "revoke": true})).await;
    assert_eq!(status, 200, "{d3}");
    let sig3 = sign(&secret, d3["digest"].as_str().unwrap());
    let (status, _) = env
        .post_as(
            &session,
            &csrf,
            "/ai/v1/account/authorization",
            json!({"account": account, "authVersion": 2, "signature": sig3}),
        )
        .await;
    assert_eq!(status, 200);
    let (_, a) = env.get_as(&session, "/ai/v1/account").await;
    assert_eq!((a["linked"].clone(), a["authorization"]["authVersion"].clone()), (json!(false), json!(2)));

    // This computer's join code for an account carries a proof that verifies.
    let (status, j) = env.post_as(&session, &csrf, "/ai/v1/account/join-code", json!({"account": account})).await;
    assert_eq!(status, 200, "{j}");
    let jc = ai_keys::grant::JoinCode::parse(j["code"].as_str().unwrap()).unwrap();
    assert_eq!(jc.pubkey, mine);
    assert_eq!(jc.network_id, encode0x(default.id()));
    assert!(jc.check(&ai_keys::provisional::registry_domain(), default.id()).is_ok());

    // Bad requests are named.
    let (status, _) =
        env.post_as(&session, &csrf, "/ai/v1/account/draft", json!({"account": "0x12", "keys": [mine]})).await;
    assert_eq!(status, 400);
    let (status, _) = env.post_as(&session, &csrf, "/ai/v1/account/draft", json!({"account": account})).await;
    assert_eq!(status, 400, "no keys and no revoke");
}

/// An authorization counts on the network it names. When the config names
/// another network, the page sees the old one as for another network, and
/// links nothing until the wallet signs one for the new network. A file
/// from before authorizations named a network shows the same way.
#[tokio::test]
async fn an_authorization_for_another_network_links_nothing() {
    let env = setup("network", true).await;
    let data = env.data.clone().unwrap();
    let (session, csrf) = env.sign_in().await;
    let (secret, account) = wallet();
    let lab_a = ai_net::NetworkId::new("lab-a").unwrap();
    let lab_b = ai_net::NetworkId::new("lab-b").unwrap();
    env.state.set_configured_network(lab_a.clone());
    let mine = env.get_as(&session, "/ai/v1/account").await.1["servingKey"].as_str().unwrap().to_string();
    let (_, d) =
        env.post_as(&session, &csrf, "/ai/v1/account/draft", json!({"account": account, "keys": [mine]})).await;
    assert_eq!(d["network"], json!({"name": "lab-a", "id": encode0x(lab_a.id())}));
    let digest = d["digest"].as_str().unwrap().to_string();

    // Drafted on lab-a; the config now names lab-b: it can't be signed.
    env.state.set_configured_network(lab_b.clone());
    let body = json!({"account": account, "authVersion": 1, "signature": sign(&secret, &digest)});
    let (status, e) = env.post_as(&session, &csrf, "/ai/v1/account/authorization", body.clone()).await;
    assert_eq!(status, 409, "{e}");
    assert!(e["error"]["message"].as_str().unwrap().contains("was drafted for another network"), "{e}");
    // Back on lab-a it is kept.
    env.state.set_configured_network(lab_a.clone());
    assert_eq!(env.post_as(&session, &csrf, "/ai/v1/account/authorization", body).await.0, 200);
    assert_eq!(env.get_as(&session, "/ai/v1/account").await.1["linked"], true);

    // On lab-b it shows, for another network, and links nothing.
    env.state.set_configured_network(lab_b.clone());
    let (_, a) = env.get_as(&session, "/ai/v1/account").await;
    assert_eq!((a["linked"].clone(), a["published"].clone()), (json!(false), json!(false)));
    assert_eq!(a["network"]["name"], "lab-b");
    assert_eq!(a["authorization"]["authVersion"], 1);
    assert_eq!(a["authorization"]["forThisNetwork"], false);
    assert_eq!(a["authorization"]["networkId"], encode0x(lab_a.id()));
    let (status, e) = env.get_as(&session, "/ai/v1/account/authorization").await;
    assert_eq!(status, 404);
    assert!(e["error"]["message"].as_str().unwrap().contains("for the network lab-b"), "{e}");
    // Signed again for lab-b: number 2, and linked there.
    let (_, d2) =
        env.post_as(&session, &csrf, "/ai/v1/account/draft", json!({"account": account, "keys": [mine]})).await;
    assert_eq!(d2["authVersion"], 2);
    let body =
        json!({"account": account, "authVersion": 2, "signature": sign(&secret, d2["digest"].as_str().unwrap())});
    assert_eq!(env.post_as(&session, &csrf, "/ai/v1/account/authorization", body).await.0, 200);
    let (_, a) = env.get_as(&session, "/ai/v1/account").await;
    assert_eq!((a["linked"].clone(), a["authorization"]["forThisNetwork"].clone()), (json!(true), json!(true)));
    // lab-a still has its own.
    env.state.set_configured_network(lab_a.clone());
    let (_, a) = env.get_as(&session, "/ai/v1/account").await;
    assert_eq!((a["linked"].clone(), a["authorization"]["authVersion"].clone()), (json!(true), json!(1)));

    // A file written before authorizations named a network: its number is
    // the highest, it shows, and it names no network.
    let mut old: Value =
        serde_json::from_str(&std::fs::read_to_string(data.join("account").join(format!("{account}-2.json"))).unwrap())
            .unwrap();
    old["format"] = json!(1);
    old["authVersion"] = json!(3);
    old["signedUnix"] = json!(u64::MAX >> 12);
    old.as_object_mut().unwrap().remove("networkId");
    std::fs::write(data.join("account").join(format!("{account}-3.json")), old.to_string()).unwrap();
    let lab_c = ai_net::NetworkId::new("lab-c").unwrap();
    env.state.set_configured_network(lab_c);
    let (_, a) = env.get_as(&session, "/ai/v1/account").await;
    assert_eq!(a["linked"], false);
    assert_eq!(a["authorization"]["authVersion"], 3);
    assert_eq!(
        (a["authorization"]["networkId"].clone(), a["authorization"]["forThisNetwork"].clone()),
        (json!(""), json!(false))
    );
}

#[tokio::test]
async fn without_a_data_folder_the_account_routes_say_so() {
    let env = setup("nodata", false).await;
    let r = env.client.get(format!("{}/ai/v1/account", env.base)).bearer_auth(OWNER).send().await.unwrap();
    assert_eq!(r.status(), 503);
    // An app key never reaches them.
    let r = env.client.get(format!("{}/ai/v1/account", env.base)).bearer_auth("6529ai_nope").send().await.unwrap();
    assert_eq!(r.status(), 401);
}

/// A stand-in for the service's network switch: it keeps what the routes
/// hand it.
#[derive(Default)]
struct FakeSwitch {
    calls: std::sync::Mutex<Vec<String>>,
}

impl ai_api::setup::NetworkSwitch for FakeSwitch {
    fn choice(&self) -> ai_api::setup::NetworkChoiceView {
        ai_api::setup::NetworkChoiceView {
            use_network: true,
            serve: false,
            from_page: true,
            name: "6529-ai-test-1".into(),
            providers: 0,
            added: self.calls.lock().unwrap().iter().filter(|c| c.starts_with("add")).count(),
            transport: "tor".into(),
            transport_from_page: false,
            allow_direct: false,
            offer: None,
            offer_from_page: false,
            models: vec![],
            whom: ai_api::setup::Whom::default(),
            whom_from_page: false,
            list: vec![],
            removed: vec![],
            failed: None,
        }
    }
    fn set(&self, choice: ai_api::setup::NetworkChoice) -> ai_api::offers::SwitchFuture<'_> {
        self.calls.lock().unwrap().push(format!("set {} {}", choice.use_network, choice.serve));
        Box::pin(async { Ok(()) })
    }
    fn settings(&self, s: ai_api::setup::NetworkSettings) -> ai_api::offers::SwitchFuture<'_> {
        self.calls.lock().unwrap().push(format!("settings {:?} {:?}", s.transport, s.offer));
        Box::pin(async move {
            match s.transport.as_deref() {
                Some("pigeon") => Err("\"pigeon\" is not a transport".to_string()),
                _ => Ok(()),
            }
        })
    }
    fn add_provider(&self, p: ai_api::setup::ProviderBody) -> Result<(), String> {
        if p.contact.is_empty() {
            return Err("contact gives 0 addresses, and takes 1 to 3".into());
        }
        self.calls.lock().unwrap().push(format!("add {}", p.contact.join(" ")));
        Ok(())
    }
    fn remove_provider(&self, key: &str) -> Result<(), String> {
        if key == "nobody" {
            return Err("no provider on the list has the key nobody".into());
        }
        self.calls.lock().unwrap().push(format!("remove {key}"));
        Ok(())
    }
}

#[tokio::test]
async fn the_networks_page_routes_need_the_owner_and_reach_the_switch() {
    let env = setup("network-page", true).await;
    let (session, csrf) = env.sign_in().await;
    let add = json!({"contact": ["/ip4/198.51.100.7/tcp/4529"]});
    // Before the service gives the page a switch.
    let (status, e) = env.post_as(&session, &csrf, "/ai/v1/network/providers", add.clone()).await;
    assert_eq!((status, e["error"]["code"].clone()), (503, json!("offer_unavailable")), "{e}");
    let fake = Arc::new(FakeSwitch::default());
    env.state.set_network_switch(Some(fake.clone()));

    // An app key, even one that may use sessions, may not change the network.
    let made: Value = env
        .client
        .post(format!("{}/ai/v1/keys", env.base))
        .bearer_auth(OWNER)
        .json(&json!({"name": "an app", "sessions": true}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let app = made["key"].as_str().expect("the new key").to_string();
    for path in
        ["/ai/v1/network", "/ai/v1/network/settings", "/ai/v1/network/providers", "/ai/v1/network/providers/remove"]
    {
        let r = env.client.post(format!("{}{path}", env.base)).bearer_auth(&app).json(&json!({})).send().await.unwrap();
        assert_eq!(r.status(), 403, "{path}");
        // The page's session needs its CSRF token for a change.
        let r = env
            .client
            .post(format!("{}{path}", env.base))
            .header(AUTHORIZATION, session_header(&session))
            .header(ORIGIN, env.origin())
            .json(&json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 403, "{path} without the CSRF token");
    }
    assert!(fake.calls.lock().unwrap().is_empty(), "nothing reached the switch");

    let (status, n) = env.post_as(&session, &csrf, "/ai/v1/network/providers", add).await;
    assert_eq!((status, n["choice"]["added"].clone()), (200, json!(1)), "{n}");
    let (status, e) = env.post_as(&session, &csrf, "/ai/v1/network/providers", json!({"contact": []})).await;
    assert_eq!((status, e["error"]["code"].clone()), (400, json!("invalid_request")), "{e}");
    let (status, _) = env.post_as(&session, &csrf, "/ai/v1/network/providers", json!({"contact": [], "x": 1})).await;
    assert_eq!(status, 400, "an unknown field");
    let (status, _) = env
        .post_as(&session, &csrf, "/ai/v1/network/providers/remove", json!({"key": "/ip4/198.51.100.7/tcp/4529"}))
        .await;
    assert_eq!(status, 200);
    let (status, e) = env.post_as(&session, &csrf, "/ai/v1/network/providers/remove", json!({"key": "nobody"})).await;
    assert_eq!((status, e["error"]["code"].clone()), (404, json!("not_found")), "{e}");
    let (status, _) = env
        .post_as(&session, &csrf, "/ai/v1/network/settings", json!({"transport": "direct", "offer": ["qwen3-4b"]}))
        .await;
    assert_eq!(status, 200);
    let (status, e) = env.post_as(&session, &csrf, "/ai/v1/network/settings", json!({"transport": "pigeon"})).await;
    assert_eq!((status, e["error"]["code"].clone()), (409, json!("network_failed")), "{e}");
    let many: Vec<String> = (0..65).map(|i| format!("0x{i:040x}")).collect();
    let (status, _) = env
        .post_as(
            &session,
            &csrf,
            "/ai/v1/network/settings",
            json!({"whom": {"requireAccount": true, "allowAccounts": many}}),
        )
        .await;
    assert_eq!(status, 400, "at most 64 accounts");
    let (status, _) = env.post_as(&session, &csrf, "/ai/v1/network", json!({"use": true, "serve": false})).await;
    assert_eq!(status, 200);
    assert_eq!(
        *fake.calls.lock().unwrap(),
        [
            "add /ip4/198.51.100.7/tcp/4529",
            "remove /ip4/198.51.100.7/tcp/4529",
            "settings Some(\"direct\") Some([\"qwen3-4b\"])",
            "settings Some(\"pigeon\") None",
            "set true false",
        ]
    );
}
