use std::sync::Mutex as StdMutex;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::*;
use crate::registry::{IndexRef, RegistrySettings};

/// Any well-formed CID: the stand-in gateway serves whatever path it gets.
const CID: &str = "bafybeigdyrzt5sfp7udm7hu76uh7y26nf3efuylqabf3oclgtqy55fbzdi";
const SOURCE_CID: &str = "bafybeihkoviema7g3gxyt6la7vd5ho32ictqbilu3wnlo3rs7ewhnp7lly";

fn hex_sha(data: &[u8]) -> String {
    ai_models::fetch::hex(&Sha256::digest(data))
}

/// A guest archive of `members` (name, bytes), as build.sh makes one: a
/// ustar tar compressed with zstd.
fn archive_of(members: &[(&str, &[u8])]) -> Vec<u8> {
    let mut b = tar::Builder::new(Vec::new());
    for (name, data) in members {
        let mut h = tar::Header::new_ustar();
        h.set_size(data.len() as u64);
        h.set_mode(0o644);
        h.set_entry_type(tar::EntryType::Regular);
        b.append_data(&mut h, name, *data).unwrap();
    }
    let tar = b.into_inner().unwrap();
    ruzstd::encoding::compress_to_vec(&tar[..], ruzstd::encoding::CompressionLevel::Fastest)
}

struct Fixture {
    kernel: Vec<u8>,
    rootfs: Vec<u8>,
    archive: Vec<u8>,
}

fn fixture() -> Fixture {
    let kernel: Vec<u8> = (0..40_000u32).map(|i| (i % 251) as u8).collect();
    let rootfs: Vec<u8> = (0..300_000u32).map(|i| (i % 13) as u8).collect();
    let archive = archive_of(&[("vmlinux", &kernel), ("manifest.txt", b"linux 6.18.63\n"), ("rootfs.ext4", &rootfs)]);
    Fixture { kernel, rootfs, archive }
}

/// pins/guest.tsv with one x86_64 guest whose files are `f`'s.
fn table(f: &Fixture) -> String {
    let rows = [
        "name\trelease\turl\tsha256\tbytes\tlicense\tstatus\tcid".to_string(),
        "linux\t6.18.63\thttps://cdn.kernel.org/x.tar.xz\t81764a545072d160748beff4d9de2e7d95aa9f16e8261110288f067a2cc61d71\t155385176\tGPL-2.0-only\tchecked\t-".into(),
        format!("vmlinux\t6.18.63\t-\t{}\t{}\tGPL-2.0-only\tbuilt\t-", hex_sha(&f.kernel), f.kernel.len()),
        format!("rootfs.ext4\ttrixie\t-\t{}\t{}\tper package\tbuilt\t-", hex_sha(&f.rootfs), f.rootfs.len()),
        format!(
            "6529-ai-guest-x86_64.tar.zst\t6.18.63\t-\t{}\t{}\tper package\tbuilt\t{CID}",
            hex_sha(&f.archive),
            f.archive.len()
        ),
        format!("guest-source\ttrixie\t-\t-\t900000000\tper package\tbuilt\t{SOURCE_CID}"),
        format!("guest-folder\ttrixie\t-\t-\t1200000000\tper package\tbuilt\t{SOURCE_CID}"),
    ];
    rows.join("\n") + "\n"
}

fn pin_of(f: &Fixture) -> GuestPin {
    GuestPin::parse(&table(f), GuestArch::X86_64).unwrap()
}

fn guest(data: &Path, pin: GuestPin) -> Guest {
    let fetcher = Fetcher::new(download_dir(data), 0).unwrap().with_retry(1, Duration::ZERO);
    Guest::new(pin, data, fetcher)
}

fn registry(dir: &Path, gateways: Vec<String>) -> Registry {
    let settings = RegistrySettings {
        index: IndexRef::File(dir.join("index.json")),
        gateways,
        peers: Vec::new(),
        territory: Vec::new(),
    };
    let fetcher = Arc::new(Fetcher::new(dir.join("registry"), 0).unwrap());
    Registry::new(settings, fetcher, Arc::new(tokio::sync::Semaphore::new(1))).unwrap()
}

/// A stand-in IPFS gateway that serves `body` at every path, honoring a
/// `Range: bytes=N-` request, and keeps each request's range, "" for none.
struct Gateway {
    base: String,
    ranges: Arc<StdMutex<Vec<String>>>,
}

async fn gateway(body: Vec<u8>) -> Gateway {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let ranges = Arc::new(StdMutex::new(Vec::new()));
    let (body, seen) = (Arc::new(body), ranges.clone());
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let (body, seen) = (body.clone(), seen.clone());
            tokio::spawn(async move {
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    if sock.read(&mut byte).await.unwrap_or(0) == 0 {
                        return;
                    }
                    head.push(byte[0]);
                }
                let head = String::from_utf8_lossy(&head).to_lowercase();
                let from = head
                    .lines()
                    .find_map(|l| l.strip_prefix("range: bytes="))
                    .and_then(|r| r.trim().trim_end_matches('-').parse::<usize>().ok());
                seen.lock().unwrap().push(from.map(|n| n.to_string()).unwrap_or_default());
                let reply = match from {
                    Some(n) => format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {n}-{}/{}\r\nConnection: close\r\n\r\n",
                        body.len() - n,
                        body.len() - 1,
                        body.len()
                    ),
                    None => format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()),
                };
                let _ = sock.write_all(reply.as_bytes()).await;
                let _ = sock.write_all(&body[from.unwrap_or(0)..]).await;
            });
        }
    });
    Gateway { base, ranges }
}

fn temp() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ai-guest-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn the_pins_this_build_carries_name_a_guest_for_each_processor() {
    for (arch, archive, kernel) in [
        (GuestArch::X86_64, "6529-ai-guest-x86_64.tar.zst", "vmlinux"),
        (GuestArch::Arm64, "6529-ai-guest-arm64.tar.zst", "Image"),
    ] {
        let pin = GuestPin::parse(PINS_TSV, arch).unwrap();
        assert_eq!(pin.archive.name, archive);
        assert_eq!(pin.kernel.name, kernel);
        assert_eq!(pin.rootfs.name, "rootfs.ext4");
        assert_eq!(pin.id().len(), 16);
        assert!(pin.archive.bytes < pin.unpacked_bytes(), "{pin:?}");
        assert!(pin.source_bytes > 0 && pin.folder_bytes > pin.source_bytes, "{pin:?}");
    }
    assert!(GuestPin::this_build().is_ok());
}

#[test]
fn a_table_missing_a_row_or_with_a_bad_hash_or_cid_is_refused() {
    let f = fixture();
    let good = table(&f);
    assert!(GuestPin::parse(&good, GuestArch::X86_64).is_ok());
    let e = GuestPin::parse(&good, GuestArch::Arm64).unwrap_err();
    assert!(e.contains("no row 6529-ai-guest-arm64.tar.zst"), "{e}");
    let no_source: String = good.lines().filter(|l| !l.starts_with("guest-source")).map(|l| format!("{l}\n")).collect();
    let e = GuestPin::parse(&no_source, GuestArch::X86_64).unwrap_err();
    assert!(e.contains("no row guest-source"), "{e}");
    let bad_sha = good.replace(&hex_sha(&f.kernel), &hex_sha(&f.kernel).to_uppercase());
    let e = GuestPin::parse(&bad_sha, GuestArch::X86_64).unwrap_err();
    assert!(e.contains("no SHA-256 in lowercase hex"), "{e}");
    let e = GuestPin::parse(&good.replacen(CID, "not-a-cid", 1), GuestArch::X86_64).unwrap_err();
    assert!(e.contains("is no CID"), "{e}");
    let e = GuestPin::parse(&good.replace("\tcid", "\tother"), GuestArch::X86_64).unwrap_err();
    assert!(e.contains("no cid column"), "{e}");
}

#[tokio::test]
async fn a_guest_downloads_from_a_gateway_and_unpacks_each_file_checked() {
    let f = fixture();
    let data = temp();
    let gw = gateway(f.archive.clone()).await;
    let reg = registry(&data, vec![gw.base.clone()]);
    let g = guest(&data, pin_of(&f));
    assert_eq!(g.view(&[]).state, GuestState::Missing);
    assert!(g.ready().is_none());

    let files = g.ensure(Some(&reg), None).await.unwrap();
    assert_eq!(std::fs::read(&files.kernel).unwrap(), f.kernel);
    assert_eq!(std::fs::read(&files.rootfs).unwrap(), f.rootfs);
    assert!(files.kernel.starts_with(guest_dir(&data).join(g.pin().id())));
    assert_eq!(g.ready(), Some(files));
    let v = g.view(std::slice::from_ref(&gw.base));
    assert_eq!(v.state, GuestState::Ready);
    assert_eq!(v.folder_url.unwrap(), format!("{}/ipfs/{SOURCE_CID}/", gw.base));
    // The archive goes once it is unpacked.
    assert!(!download_dir(&data).join(g.pin().id()).exists());
    assert_eq!(*gw.ranges.lock().unwrap(), vec![String::new()]);

    // Another start finds it on disk, with no download.
    let again = guest(&data, pin_of(&f));
    assert!(again.ready().is_some());
    assert_eq!(again.view(&[]).state, GuestState::Ready);
    again.ensure(Some(&reg), None).await.unwrap();
    assert_eq!(gw.ranges.lock().unwrap().len(), 1);
    let _ = std::fs::remove_dir_all(&data);
}

#[tokio::test]
async fn a_partial_download_resumes_where_it_stopped() {
    let f = fixture();
    let data = temp();
    let gw = gateway(f.archive.clone()).await;
    let reg = registry(&data, vec![gw.base.clone()]);
    let g = guest(&data, pin_of(&f));
    // What an earlier run left: the first half, in the fetcher's part file.
    let folder = download_dir(&data).join(g.pin().id());
    std::fs::create_dir_all(&folder).unwrap();
    let half = f.archive.len() / 2;
    std::fs::write(folder.join(format!("{}.part", g.pin().archive.name)), &f.archive[..half]).unwrap();
    // A restart clears an earlier build's download, and keeps this one.
    let other = download_dir(&data).join("0000000000000000");
    std::fs::create_dir_all(&other).unwrap();
    g.remove_old();
    assert!(!other.exists() && folder.join(format!("{}.part", g.pin().archive.name)).exists());

    g.ensure(Some(&reg), None).await.unwrap();
    assert_eq!(*gw.ranges.lock().unwrap(), vec![half.to_string()]);
    assert!(g.ready().is_some());
    let _ = std::fs::remove_dir_all(&data);
}

#[tokio::test]
async fn a_partial_download_of_other_bytes_fails_its_hash_and_is_done_again() {
    let f = fixture();
    let data = temp();
    let gw = gateway(f.archive.clone()).await;
    let reg = registry(&data, vec![gw.base.clone()]);
    let g = guest(&data, pin_of(&f));
    let folder = download_dir(&data).join(g.pin().id());
    std::fs::create_dir_all(&folder).unwrap();
    let half = f.archive.len() / 2;
    let part = folder.join(format!("{}.part", g.pin().archive.name));
    std::fs::write(&part, vec![0x5a; half]).unwrap();

    let e = g.ensure(Some(&reg), None).await.unwrap_err();
    assert!(e.contains("differs from the one this build of 6529 AI accepts"), "{e}");
    assert!(!part.exists(), "the part that failed its hash is deleted");
    assert_eq!(g.view(&[]).state, GuestState::Failed);
    assert_eq!(g.view(&[]).reason.as_deref(), Some(e.as_str()));

    // The next try starts over from the first byte.
    g.ensure(Some(&reg), None).await.unwrap();
    assert_eq!(*gw.ranges.lock().unwrap(), vec![half.to_string(), String::new()]);
    assert_eq!(g.view(&[]).state, GuestState::Ready);
    let _ = std::fs::remove_dir_all(&data);
}

#[tokio::test]
async fn an_archive_whose_hash_differs_is_refused_and_nothing_is_unpacked() {
    let f = fixture();
    let data = temp();
    // The same length, other bytes: what a gateway sending something else
    // looks like.
    let mut other = f.archive.clone();
    let last = other.len() - 1;
    other[last] ^= 0xff;
    let gw = gateway(other).await;
    let reg = registry(&data, vec![gw.base.clone()]);
    let g = guest(&data, pin_of(&f));
    let e = g.ensure(Some(&reg), None).await.unwrap_err();
    assert!(e.contains("does not match its pin") && e.contains("SHA-256 is"), "{e}");
    assert!(g.ready().is_none());
    assert!(!guest_dir(&data).join(g.pin().id()).exists());
    let _ = std::fs::remove_dir_all(&data);
}

#[tokio::test]
async fn offline_the_message_says_to_check_the_connection_and_try_again() {
    let f = fixture();
    let data = temp();
    // A port nothing listens on, as a computer with no network finds every
    // gateway.
    let closed = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", l.local_addr().unwrap())
    };
    let reg = registry(&data, vec![closed]);
    let g = guest(&data, pin_of(&f));
    g.accept().unwrap();
    let e = g.ensure(Some(&reg), None).await.unwrap_err();
    assert!(e.starts_with("the Linux guest didn't download: "), "{e}");
    assert!(e.ends_with("Check that this computer is online, then try again"), "{e}");
    let v = g.view(&[]);
    assert_eq!((v.state, v.reason.as_deref()), (GuestState::Failed, Some(e.as_str())));

    // With no gateway at all and IPFS off, it says what to change.
    let none = registry(&data, Vec::new());
    let e = g.ensure(Some(&none), None).await.unwrap_err();
    assert!(e.contains("the IPFS offer is off, and [registry] in the config names no gateways"), "{e}");
    let _ = std::fs::remove_dir_all(&data);
}

#[tokio::test]
async fn a_build_that_pins_another_guest_fetches_it_and_removes_the_old_one() {
    let data = temp();
    let old = fixture();
    let gw_old = gateway(old.archive.clone()).await;
    guest(&data, pin_of(&old)).ensure(Some(&registry(&data, vec![gw_old.base.clone()])), None).await.unwrap();
    let old_home = guest_dir(&data).join(pin_of(&old).id());
    assert!(old_home.is_dir());

    let mut new = fixture();
    new.rootfs.push(7);
    new.archive = archive_of(&[("vmlinux", &new.kernel), ("rootfs.ext4", &new.rootfs)]);
    let gw_new = gateway(new.archive.clone()).await;
    let g = guest(&data, pin_of(&new));
    assert!(g.ready().is_none(), "the old guest is not this build's");
    g.ensure(Some(&registry(&data, vec![gw_new.base.clone()])), None).await.unwrap();
    assert!(g.ready().is_some());
    assert!(!old_home.exists(), "the old guest is removed");
    let _ = std::fs::remove_dir_all(&data);
}

#[test]
fn the_agreement_to_download_is_kept_in_the_data_folder() {
    let f = fixture();
    let data = temp();
    let g = guest(&data, pin_of(&f));
    assert!(!g.accepted() && !g.view(&[]).accepted);
    g.accept().unwrap();
    assert!(guest(&data, pin_of(&f)).accepted());
    assert!(g.not_accepted_words().contains("POST /ai/v1/guest"));
    g.begin();
    assert_eq!(g.view(&[]).state, GuestState::Fetching);
    assert_eq!(
        g.progress_words(),
        format!("downloading the Linux guest: 0 bytes of {}", size_text(g.pin().archive.bytes))
    );
    let _ = std::fs::remove_dir_all(&data);
}

#[test]
fn sizes_read_as_the_page_writes_them() {
    for (bytes, words) in [
        (0, "0 bytes"),
        (999, "999 bytes"),
        (12_000_000, "12.0 MB"),
        (74_598_615, "74.6 MB"),
        (75_233_512, "75.2 MB"),
        (483_662_336, "484 MB"),
        (1_500_000_000, "1.5 GB"),
    ] {
        assert_eq!(size_text(bytes), words);
    }
}

/// Unpacks `archive` with `f`'s pins into a new folder.
fn unpack_fixture(f: &Fixture, archive: &[u8]) -> Result<PathBuf, String> {
    let dir = temp();
    let path = dir.join("guest.tar.zst");
    std::fs::write(&path, archive).unwrap();
    let into = dir.join("out");
    std::fs::create_dir_all(&into).unwrap();
    unpack(&path, &into, &pin_of(f)).map(|()| into)
}

#[test]
fn unpacking_takes_only_the_pinned_files_whole() {
    let f = fixture();
    let into = unpack_fixture(&f, &f.archive).unwrap();
    assert_eq!(std::fs::read(into.join("vmlinux")).unwrap(), f.kernel);
    assert_eq!(std::fs::read(into.join("rootfs.ext4")).unwrap(), f.rootfs);
    assert_eq!(std::fs::read_to_string(into.join("manifest.txt")).unwrap(), "linux 6.18.63\n");

    let refused = |members: &[(&str, &[u8])], says: &str| {
        let e = unpack_fixture(&f, &archive_of(members)).unwrap_err();
        assert!(e.contains(says), "{says}: {e}");
    };
    refused(
        &[("vmlinux", &f.kernel), ("rootfs.ext4", &f.rootfs), ("extra", b"x")],
        "which the guest's pins don't name",
    );
    refused(&[("vmlinux", &f.kernel)], "holds no rootfs.ext4");
    refused(&[("vmlinux", &f.kernel), ("vmlinux", &f.kernel), ("rootfs.ext4", &f.rootfs)], "vmlinux twice");
    refused(&[("vmlinux", &f.kernel[1..]), ("rootfs.ext4", &f.rootfs)], "its pin says 40000");
    let mut flipped = f.rootfs.clone();
    flipped[9] ^= 1;
    refused(&[("vmlinux", &f.kernel), ("rootfs.ext4", &flipped)], "has SHA-256");
    refused(&[("boot/vmlinux", &f.kernel), ("rootfs.ext4", &f.rootfs)], "no plain file name");
    // The tar crate's builder refuses "..", so this name goes into the
    // header by hand, as a hostile archive would have it.
    let mut b = tar::Builder::new(Vec::new());
    let mut h = tar::Header::new_ustar();
    h.as_ustar_mut().unwrap().name[..10].copy_from_slice(b"../vmlinux");
    h.set_size(f.kernel.len() as u64);
    h.set_mode(0o644);
    h.set_entry_type(tar::EntryType::Regular);
    h.set_cksum();
    b.append(&h, &f.kernel[..]).unwrap();
    let tar = b.into_inner().unwrap();
    let zst = ruzstd::encoding::compress_to_vec(&tar[..], ruzstd::encoding::CompressionLevel::Fastest);
    let e = unpack_fixture(&f, &zst).unwrap_err();
    assert!(e.contains("no plain file name"), "{e}");
    let big = vec![b'm'; (MANIFEST_MAX_BYTES + 1) as usize];
    refused(&[("vmlinux", &f.kernel), ("rootfs.ext4", &f.rootfs), ("manifest.txt", &big)], "more than");

    // A link where the kernel should be.
    let mut b = tar::Builder::new(Vec::new());
    let mut h = tar::Header::new_ustar();
    h.set_entry_type(tar::EntryType::Symlink);
    h.set_size(0);
    b.append_link(&mut h, "vmlinux", "/etc/passwd").unwrap();
    let tar = b.into_inner().unwrap();
    let zst = ruzstd::encoding::compress_to_vec(&tar[..], ruzstd::encoding::CompressionLevel::Fastest);
    let e = unpack_fixture(&f, &zst).unwrap_err();
    assert!(e.contains("is not a plain file"), "{e}");

    let e = unpack_fixture(&f, b"not zstd at all").unwrap_err();
    assert!(e.contains("is no zstd archive"), "{e}");
}

/// Appends a ustar header of `kind` named `name`, then `data`, as given:
/// the builder adds no long name or pax header of its own.
fn append_raw(b: &mut tar::Builder<Vec<u8>>, kind: tar::EntryType, name: &str, data: &[u8]) {
    let mut h = tar::Header::new_ustar();
    h.set_size(data.len() as u64);
    h.set_entry_type(kind);
    h.set_mode(0o644);
    h.as_ustar_mut().unwrap().name[..name.len()].copy_from_slice(name.as_bytes());
    h.set_cksum();
    b.append(&h, data).unwrap();
}

/// One pax record, `LEN key=value\n`, where LEN counts the whole record
/// with its own digits.
fn pax_record(key: &str, value: &str) -> String {
    let rest = key.len() + value.len() + 3;
    let mut len = rest + 1;
    while len != rest + len.to_string().len() {
        len = rest + len.to_string().len();
    }
    format!("{len} {key}={value}\n")
}

#[test]
fn pax_headers_describe_the_file_after_them() {
    let f = fixture();
    // A pax header with the kernel's size, then a GNU long name, then the
    // kernel: the pax keys belong to the kernel, after both headers. Then a
    // pax header that names the image after it.
    let mut b = tar::Builder::new(Vec::new());
    let size = pax_record("size", &f.kernel.len().to_string());
    append_raw(&mut b, tar::EntryType::XHeader, "PaxHeader", size.as_bytes());
    append_raw(&mut b, tar::EntryType::GNULongName, "././@LongLink", b"vmlinux\0");
    append_raw(&mut b, tar::EntryType::Regular, "placeholder", &f.kernel);
    let path = pax_record("path", "rootfs.ext4");
    append_raw(&mut b, tar::EntryType::XHeader, "PaxHeader", path.as_bytes());
    append_raw(&mut b, tar::EntryType::Regular, "image", &f.rootfs);
    append_raw(&mut b, tar::EntryType::Regular, "manifest.txt", b"linux 6.18.63\n");
    let tar = b.into_inner().unwrap();
    let zst = ruzstd::encoding::compress_to_vec(&tar[..], ruzstd::encoding::CompressionLevel::Fastest);

    let into = unpack_fixture(&f, &zst).unwrap();
    let mut names: Vec<String> =
        std::fs::read_dir(&into).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    assert_eq!(names, ["manifest.txt", "rootfs.ext4", "vmlinux"]);
    assert_eq!(std::fs::read(into.join("vmlinux")).unwrap(), f.kernel);
    assert_eq!(std::fs::read(into.join("rootfs.ext4")).unwrap(), f.rootfs);
    assert_eq!(std::fs::read_to_string(into.join("manifest.txt")).unwrap(), "linux 6.18.63\n");
}
