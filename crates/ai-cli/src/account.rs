//! `account link-test-wallet FILE`: links this computer's serving key to a
//! test account whose wallet secret is a file on this computer, with no
//! wallet app and no person at the keys. It is for a test network of
//! machines, such as the AWS test, where each machine authorizes itself.
//!
//! The command drafts the authorization the Keys screen would, signs its
//! digest with the secret, and hands the signature to the service, which
//! checks it as it checks a wallet's. Whoever reads the file can sign for
//! that account, so the secret must belong to a throwaway account that
//! holds nothing.

use std::path::Path;

use serde_json::json;

use crate::Api;

/// The secp256k1 secret in `path`: 64 hex digits, with or without `0x`.
///
/// # Errors
///
/// The file can't be read, or holds anything else.
pub(crate) fn read_secret(path: &Path) -> Result<[u8; 32], String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let hex = text.trim();
    let hex = hex.strip_prefix("0x").unwrap_or(hex);
    if hex.len() != 64 {
        return Err(format!("{} must hold a wallet secret of 64 hex digits", path.display()));
    }
    ai_keys::hex::decode_fixed::<32>(&format!("0x{hex}"))
        .map_err(|e| format!("{} must hold a wallet secret of 64 hex digits: {e}", path.display()))
}

/// Drafts an authorization of this computer's serving key for the test
/// account, signs it with the account's secret, and keeps it.
pub(crate) async fn link_test_wallet(api: &Api, path: &Path) -> Result<String, String> {
    let secret = read_secret(path)?;
    let account = ai_keys::eip712::address_of_secret(&secret)
        .map_err(|e| format!("{} does not hold a usable secp256k1 secret: {e}", path.display()))?
        .to_string();
    let me = api.call(reqwest::Method::GET, "/ai/v1/account", None).await?;
    let key = me["servingKey"].as_str().ok_or("the service did not give this computer's serving key")?.to_string();
    let draft = api
        .call(reqwest::Method::POST, "/ai/v1/account/draft", Some(json!({"account": account, "keys": [key]})))
        .await?;
    let digest = draft["digest"].as_str().ok_or("the draft has no digest")?;
    let digest = ai_keys::hex::decode_fixed::<32>(digest).map_err(|e| format!("the draft's digest: {e}"))?;
    let signature = ai_keys::eip712::sign(&secret, &digest).map_err(|e| format!("signing the draft: {e}"))?;
    let body = json!({
        "account": account,
        "authVersion": draft["authVersion"],
        "signature": ai_keys::hex::encode0x(&signature),
    });
    let kept = api.call(reqwest::Method::POST, "/ai/v1/account/authorization", Some(body)).await?;
    Ok(format!(
        "this computer's serving key {key} is linked to the test account {account}, by authorization {}\n",
        kept["authVersion"]
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_file_holds_64_hex_digits() {
        let dir = std::env::temp_dir().join(format!("ai-cli-secret-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("wallet.key");
        std::fs::write(&path, format!("0x{}\n", "11".repeat(32))).unwrap();
        assert_eq!(read_secret(&path).unwrap(), [0x11; 32]);
        std::fs::write(&path, "11".repeat(32)).unwrap();
        assert_eq!(read_secret(&path).unwrap(), [0x11; 32]);
        for bad in ["", "0x12", &"zz".repeat(32)] {
            std::fs::write(&path, bad).unwrap();
            assert!(read_secret(&path).is_err(), "{bad}");
        }
        assert!(read_secret(&dir.join("missing")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_test_wallet_links_this_computers_key() {
        use std::sync::Arc;
        let data = std::env::temp_dir().join(format!("ai-cli-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        std::fs::create_dir_all(&data).unwrap();
        let token = "owner-token-for-cli-tests";
        let engines = ai_engines::Engines::new(ai_engines::SupervisorOptions::default()).unwrap();
        let store = Arc::new(ai_store::Store::open_in_memory().unwrap());
        let mode = ai_api::Mode::Local;
        let state = ai_api::ApiState::with_offers(
            engines,
            store,
            token.into(),
            mode,
            ai_api::Offers::new(),
            Some(data.clone()),
        )
        .unwrap();
        let running = ai_api::serve_local(state, 0).await.unwrap();
        let info = ai_api::ApiInfo {
            url: format!("http://127.0.0.1:{}", running.port),
            token: token.into(),
            pid: std::process::id(),
            api: ai_api::discovery::API_VERSION,
        };
        ai_api::write_api_info(&data, &info).unwrap();
        let wallet = data.join("wallet.key");
        std::fs::write(&wallet, "42".repeat(32)).unwrap();
        let api = Api::connect(&data).await.unwrap();
        let said = link_test_wallet(&api, &wallet).await.unwrap();
        let account = ai_keys::eip712::address_of_secret(&[0x42; 32]).unwrap().to_string();
        assert!(said.contains(&account), "{said}");
        let me = api.call(reqwest::Method::GET, "/ai/v1/account", None).await.unwrap();
        assert_eq!(me["linked"], true, "{me}");
        assert_eq!(me["authorization"]["account"], account);
        // Again: the next authorization, which lists the key too.
        assert!(link_test_wallet(&api, &wallet).await.unwrap().contains("by authorization 2"));
        running.stop().await;
        let _ = std::fs::remove_dir_all(&data);
    }
}
