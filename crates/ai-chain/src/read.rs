//! Listing the providers and the model registry from chain state.
//!
//! Both lists are counted indexes: number kind 11 numbers providers and
//! kind 13 the registry's entries, from 1 to NumberCounter's `next - 1`.
//! A reader takes NumberCounter at the finalized block, then reads every
//! other record pinned to that block's height (`?height=`), so one list
//! comes from one block. It reads each record's raw value through
//! `/v1/state` and decodes it with [`crate::records`].
//!
//! The reads take the API's word for every record (see [`crate::api`]).

use ai_keys::{Address, B32};

use crate::api::{ApiError, ChainApi, Read};
use crate::records::{self, ModelEntry, Provider, ServingKey};

/// The most providers one listing reads: the newest numbers first.
pub const MAX_PROVIDERS: u64 = 256;
/// The most model entries one listing reads: the newest numbers first.
pub const MAX_MODELS: u64 = 512;

/// One provider record, with the keys its last grant lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChainProvider {
    /// Its PROVIDER number.
    pub number: u64,
    /// The account: the provider ID's last 20 bytes.
    pub address: Address,
    pub record: Provider,
    /// Each key the record lists, by index.
    pub keys: Vec<(u16, ServingKey)>,
}

impl ChainProvider {
    /// The keys whose signatures count at `t`.
    pub fn active_keys(&self, t: u64) -> Vec<B32> {
        self.keys.iter().filter(|(_, k)| k.counts_at(t)).map(|(_, k)| k.public_key).collect()
    }

    /// Why a requester skips it at `t`: paused, or no key active.
    pub fn skip_reason(&self, t: u64) -> Option<&'static str> {
        if self.record.status != records::ACTIVE {
            Some("paused")
        } else if self.active_keys(t).is_empty() {
            Some("no serving key active yet")
        } else {
            None
        }
    }
}

/// One model registry entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChainModel {
    /// Its MODEL number.
    pub number: u64,
    pub model_id: B32,
    pub entry: ModelEntry,
}

/// A listing and the block it comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listing<T> {
    pub read: Read,
    /// How many the chain numbers, `next - 1`.
    pub count: u64,
    pub items: Vec<T>,
    /// Numbers whose records couldn't be read, and why.
    pub problems: Vec<(u64, String)>,
}

fn decode<T>(r: Result<T, crate::ce::DecodeError>, what: &str) -> Result<T, String> {
    r.map_err(|e| format!("{what}: {e}"))
}

async fn state_at(api: &ChainApi, key: &[u8], height: u64) -> Result<Option<Vec<u8>>, ApiError> {
    let path_key = ai_keys::hex::encode0x(key);
    let (read, v) = api.state_path(&format!("state/{path_key}?height={height}")).await?;
    // Records from two blocks would make one listing no block's.
    if read.height != height || read.at != "finalized" {
        return Err(ApiError::Shape(format!(
            "a read pinned to finalized block {height} answered for the {} block {}",
            read.at, read.height
        )));
    }
    Ok(v)
}

/// The numbers to read: the newest `most` of `1..next`.
fn numbers(next: u64, most: u64) -> std::ops::RangeInclusive<u64> {
    let last = next.saturating_sub(1);
    let first = last.saturating_sub(most.saturating_sub(1)).max(1);
    first..=last
}

/// One record read in a listing: the API's failure stops the whole listing,
/// and a record missing or malformed is that number's problem alone.
type Item<T> = Result<Result<T, String>, ApiError>;

/// How many records a listing reads at once.
const READS_AT_ONCE: usize = 8;
/// The most time one listing may take.
pub const LISTING_BUDGET: std::time::Duration = std::time::Duration::from_secs(120);

/// Reads number `n`'s object ID of `kind`, pinned to `height`.
async fn id_of(api: &ChainApi, kind: u8, n: u64, height: u64) -> Item<B32> {
    let Some(v) = state_at(api, &records::number_to_id_key(kind, n), height).await? else {
        return Ok(Err("no NumberToId record".into()));
    };
    Ok(decode(records::decode_number_to_id(&v), "NumberToId").map(|(id, _)| id))
}

async fn provider_at(api: &ChainApi, n: u64, height: u64) -> Item<ChainProvider> {
    let id = match id_of(api, records::KIND_PROVIDER, n, height).await? {
        Ok(id) => id,
        Err(e) => return Ok(Err(e)),
    };
    if id[..12] != [0; 12] {
        return Ok(Err("a provider ID that isn't an address word".into()));
    }
    let mut a = [0u8; 20];
    a.copy_from_slice(&id[12..]);
    let Some(v) = state_at(api, &records::provider_key(&id), height).await? else {
        return Ok(Err("no Provider record".into()));
    };
    let record = match decode(Provider::decode(&v), "Provider") {
        Ok(r) => r,
        Err(e) => return Ok(Err(e)),
    };
    let mut keys = Vec::new();
    for i in &record.keys {
        let Some(k) = state_at(api, &records::serving_key_key(&id, *i), height).await? else {
            return Ok(Err(format!("no ServingKey record for index {i}")));
        };
        match decode(ServingKey::decode(&k), "ServingKey") {
            Ok(k) => keys.push((*i, k)),
            Err(e) => return Ok(Err(e)),
        }
    }
    Ok(Ok(ChainProvider { number: n, address: Address(a), record, keys }))
}

async fn model_at(api: &ChainApi, n: u64, height: u64) -> Item<ChainModel> {
    let id = match id_of(api, records::KIND_MODEL, n, height).await? {
        Ok(id) => id,
        Err(e) => return Ok(Err(e)),
    };
    let Some(v) = state_at(api, &records::model_entry_key(&id), height).await? else {
        return Ok(Err("no ModelEntry record".into()));
    };
    let entry = match decode(ModelEntry::decode(&v), "ModelEntry") {
        Ok(e) => e,
        Err(e) => return Ok(Err(e)),
    };
    if records::model_id(&entry.body) != id {
        return Ok(Err("an entry whose fields don't hash to its ID".into()));
    }
    Ok(Ok(ChainModel { number: n, model_id: id, entry }))
}

/// Reads `kind`'s counter, then each number's record with `one`, at most
/// [`READS_AT_ONCE`] at a time, newest number first, within
/// [`LISTING_BUDGET`].
async fn listing<T, F, Fut>(
    api: &ChainApi,
    kind: u8,
    most: u64,
    number_of: fn(&T) -> u64,
    one: F,
) -> Result<Listing<T>, ApiError>
where
    F: Fn(u64, u64) -> Fut,
    Fut: std::future::Future<Output = Item<T>>,
{
    use futures::stream::{self, StreamExt, TryStreamExt};
    let (read, v) = api.state(&records::number_counter_key(kind)).await?;
    // A head block can still change, so a listing reads a finalized one.
    if read.at != "finalized" {
        return Err(ApiError::Shape(format!("the counter read answered at the {} block", read.at)));
    }
    let next = match v {
        None => 1,
        Some(v) => records::decode_number_counter(&v).map_err(|e| ApiError::Shape(e.to_string()))?,
    };
    let height = read.height;
    let all = stream::iter(numbers(next, most).rev())
        .map(|n| {
            let f = one(n, height);
            async move { f.await.map(|r| (n, r)) }
        })
        .buffer_unordered(READS_AT_ONCE)
        .try_collect::<Vec<_>>();
    let done = tokio::time::timeout(LISTING_BUDGET, all)
        .await
        .map_err(|_| ApiError::Unreachable(format!("the listing took over {} s", LISTING_BUDGET.as_secs())))??;
    let mut items = Vec::new();
    let mut problems = Vec::new();
    for (n, r) in done {
        match r {
            Ok(x) => items.push(x),
            Err(e) => problems.push((n, e)),
        }
    }
    items.sort_by_key(|x| std::cmp::Reverse(number_of(x)));
    problems.sort_by_key(|(n, _)| std::cmp::Reverse(*n));
    Ok(Listing { read, count: next.saturating_sub(1), items, problems })
}

/// Lists the providers at the finalized block, the newest [`MAX_PROVIDERS`].
///
/// # Errors
///
/// The API failed, answered for another network, or the listing passed its
/// time budget. A provider whose records are missing or malformed is left
/// out and named in `problems`.
pub async fn providers(api: &ChainApi) -> Result<Listing<ChainProvider>, ApiError> {
    listing(api, records::KIND_PROVIDER, MAX_PROVIDERS, |p: &ChainProvider| p.number, |n, h| provider_at(api, n, h))
        .await
}

/// Lists the model registry at the finalized block, the newest
/// [`MAX_MODELS`], withdrawn entries included.
///
/// # Errors
///
/// As [`providers`].
pub async fn models(api: &ChainApi) -> Result<Listing<ChainModel>, ApiError> {
    listing(api, records::KIND_MODEL, MAX_MODELS, |m: &ChainModel| m.number, |n, h| model_at(api, n, h)).await
}

/// An address's balance of `asset` at the finalized block, 0 with no
/// record.
///
/// # Errors
///
/// The API's failure, or a value that isn't a Balance.
pub async fn balance(api: &ChainApi, address: &Address, asset: &B32) -> Result<(Read, u128), ApiError> {
    let (read, v) = api.state(&records::balance_key(address, asset)).await?;
    let amount = match v {
        None => 0,
        Some(v) => records::decode_balance(&v).map_err(|e| ApiError::Shape(e.to_string()))?,
    };
    Ok((read, amount))
}

/// The provider record of `account` at the finalized block, with the keys
/// it lists, or `None` without one.
///
/// # Errors
///
/// The API failed, or a record didn't decode.
pub async fn provider_of(api: &ChainApi, account: &Address) -> Result<(Read, Option<ChainProvider>), ApiError> {
    let id = crate::tx::address_word(account);
    let (read, v) = api.state(&records::provider_key(&id)).await?;
    let Some(v) = v else { return Ok((read, None)) };
    let record = Provider::decode(&v).map_err(|e| ApiError::Shape(format!("Provider: {e}")))?;
    let mut keys = Vec::new();
    for i in &record.keys {
        let k = state_at(api, &records::serving_key_key(&id, *i), read.height)
            .await?
            .ok_or_else(|| ApiError::Shape(format!("no ServingKey record for index {i}")))?;
        keys.push((*i, ServingKey::decode(&k).map_err(|e| ApiError::Shape(format!("ServingKey: {e}")))?));
    }
    let (n, _) = match state_at(api, &records::id_to_number_key(records::KIND_PROVIDER, &id), read.height).await? {
        Some(v) => records::decode_id_to_number(&v).map_err(|e| ApiError::Shape(e.to_string()))?,
        None => (0, 0),
    };
    Ok((read.clone(), Some(ChainProvider { number: n, address: *account, record, keys })))
}

/// The owner of serving key `public_key` and its newest index, at
/// `height`; `None` for a key no provider ever listed.
///
/// # Errors
///
/// The API failed, or the record didn't decode.
pub async fn key_owner(api: &ChainApi, public_key: &B32, height: u64) -> Result<Option<(B32, u16)>, ApiError> {
    match state_at(api, &records::serving_key_owner_key(public_key), height).await? {
        None => Ok(None),
        Some(v) => records::decode_serving_key_owner(&v).map(Some).map_err(|e| ApiError::Shape(e.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_numbers_are_read() {
        assert_eq!(numbers(1, 5).count(), 0, "no record yet");
        assert_eq!(numbers(4, 5), 1..=3);
        assert_eq!(numbers(11, 5), 6..=10);
        assert_eq!(numbers(2, 1), 1..=1);
    }
}
