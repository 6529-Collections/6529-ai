use super::*;

const HEX: &str = "4f1c0d6e5b3a29180f7e6d5c4b3a291807f6e5d4c3b2a1908f7e6d5c4b3a2918";

fn digest() -> String {
    format!("sha256:{HEX}")
}

#[test]
fn references_take_a_digest_and_never_a_tag() {
    let r = Reference::parse(&format!("alpine@{}", digest())).unwrap();
    assert_eq!((r.registry.as_str(), r.repository.as_str()), ("docker.io", "library/alpine"));
    assert_eq!(r.api_host(), "registry-1.docker.io");
    assert_eq!(r.to_string(), format!("docker.io/library/alpine@{}", digest()));

    let r = Reference::parse(&format!("index.docker.io/someone/tool@{}", digest())).unwrap();
    assert_eq!((r.registry.as_str(), r.repository.as_str()), ("docker.io", "someone/tool"));

    let r = Reference::parse(&format!("ghcr.io/org/team/image@{}", digest())).unwrap();
    assert_eq!((r.registry.as_str(), r.repository.as_str()), ("ghcr.io", "org/team/image"));
    assert_eq!(r.api_host(), "ghcr.io");

    let r = Reference::parse(&format!("localhost:5000/x__y.z-w@{}", digest())).unwrap();
    assert_eq!((r.registry.as_str(), r.repository.as_str()), ("localhost:5000", "x__y.z-w"));

    for bad in [
        "alpine".to_string(),
        "alpine:3.20".to_string(),
        format!("alpine:3.20@{}", digest()),
        format!("localhost:5000/x:latest@{}", digest()),
        "alpine@sha256:abc".to_string(),
        format!("alpine@sha512:{HEX}{HEX}"),
        format!("alpine@sha256:{}", HEX.to_uppercase()),
        format!("Alpine@{}", digest()),
        format!("a/../b@{}", digest()),
        format!("bad_host!/x@{}", digest()),
        format!("host:99999/x@{}", digest()),
        format!("x-@{}", digest()),
        format!("x//y@{}", digest()),
        String::new(),
        format!("{}@{}", "a".repeat(600), digest()),
    ] {
        assert!(Reference::parse(&bad).is_err(), "{bad:?}");
    }
    let tag = Reference::parse("debian:trixie").unwrap_err();
    assert!(tag.contains("names the tag \"trixie\""), "{tag}");
}

fn platform(arch: &str, variant: Option<&str>) -> String {
    match variant {
        Some(v) => format!(r#"{{"architecture":"{arch}","os":"linux","variant":"{v}"}}"#),
        None => format!(r#"{{"architecture":"{arch}","os":"linux"}}"#),
    }
}

#[test]
fn an_index_gives_the_manifest_for_this_processor() {
    let entry = |n: char, platform: &str| {
        format!(
            r#"{{"mediaType":"{OCI_MANIFEST}","digest":"sha256:{}","size":500,"platform":{platform}}}"#,
            n.to_string().repeat(64)
        )
    };
    let attestation = format!(
        r#"{{"mediaType":"{OCI_MANIFEST}","digest":"sha256:{}","size":5,"platform":{{"architecture":"unknown","os":"unknown"}}}}"#,
        "9".repeat(64)
    );
    let index = format!(
        r#"{{"schemaVersion":2,"mediaType":"{OCI_INDEX}","manifests":[{},{},{},{attestation}]}}"#,
        entry('a', &platform("amd64", None)),
        entry('b', &platform("arm", Some("v7"))),
        entry('c', &platform("arm64", Some("v8"))),
    );
    let Document::Index(list) = parse_document(index.as_bytes(), None).unwrap() else { panic!("not an index") };
    assert_eq!(choose(&list, "amd64").unwrap().digest, format!("sha256:{}", "a".repeat(64)));
    assert_eq!(choose(&list, "arm64").unwrap().digest, format!("sha256:{}", "c".repeat(64)));
    let none = choose(&list, "riscv64").unwrap_err();
    assert!(none.contains("linux/amd64, linux/arm/v7, linux/arm64/v8"), "{none}");

    // Docker's list, told apart by its Content-Type alone.
    let list = format!(r#"{{"schemaVersion":2,"manifests":[{}]}}"#, entry('d', &platform("amd64", None)));
    assert!(matches!(parse_document(list.as_bytes(), Some(DOCKER_LIST)).unwrap(), Document::Index(_)));
}

fn manifest_json(layers: &[(&str, u64)]) -> String {
    let layers: Vec<String> = layers
        .iter()
        .enumerate()
        .map(|(i, (t, size))| format!(r#"{{"mediaType":"{t}","digest":"sha256:{i:064x}","size":{size}}}"#))
        .collect();
    format!(
        r#"{{"schemaVersion":2,"mediaType":"{DOCKER_MANIFEST}","config":{{"mediaType":"application/vnd.docker.container.image.v1+json","digest":"sha256:{}","size":1000}},"layers":[{}]}}"#,
        "e".repeat(64),
        layers.join(",")
    )
}

#[test]
fn a_manifest_is_checked_before_any_layer_is_fetched() {
    let gz = "application/vnd.docker.image.rootfs.diff.tar.gzip";
    let limits = ImportLimits::from_disk(1 << 20);
    let doc = manifest_json(&[(gz, 1000), ("application/vnd.oci.image.layer.v1.tar+zstd", 2000)]);
    let Document::Manifest(m) = parse_document(doc.as_bytes(), None).unwrap() else { panic!("not a manifest") };
    assert_eq!(check_manifest(&m, &limits).unwrap(), vec![Compression::Gzip, Compression::Zstd]);

    let big = manifest_json(&[(gz, 600_000), (gz, 600_000)]);
    let Document::Manifest(m) = parse_document(big.as_bytes(), None).unwrap() else { panic!() };
    assert!(check_manifest(&m, &limits).unwrap_err().contains("more than this offer's most"));

    let foreign = manifest_json(&[("application/vnd.docker.image.rootfs.foreign.diff.tar.gzip", 10)]);
    let Document::Manifest(m) = parse_document(foreign.as_bytes(), None).unwrap() else { panic!() };
    assert!(check_manifest(&m, &limits).unwrap_err().contains("foreign layer"));

    let many: Vec<(&str, u64)> = (0..=MAX_LAYERS).map(|_| (gz, 1)).collect();
    let Document::Manifest(m) = parse_document(manifest_json(&many).as_bytes(), None).unwrap() else { panic!() };
    assert!(check_manifest(&m, &limits).unwrap_err().contains("layers, more than"));

    let mut with_urls = m.clone();
    with_urls.layers.truncate(1);
    with_urls.layers[0].urls = vec!["https://example.com/layer".into()];
    assert!(check_manifest(&with_urls, &limits).unwrap_err().contains("foreign layer"));

    let other = manifest_json(&[("application/x-shell-script", 10)]);
    let Document::Manifest(m) = parse_document(other.as_bytes(), None).unwrap() else { panic!() };
    assert!(check_manifest(&m, &limits).is_err());

    assert!(parse_document(br#"{"schemaVersion":1,"fsLayers":[]}"#, None).unwrap_err().contains("schemaVersion 1"));
    assert!(parse_document(br#"{"schemaVersion":2,"mediaType":"text/plain"}"#, None).is_err());
    assert!(parse_document(b"not json", None).is_err());
    let huge = vec![b' '; MAX_DOCUMENT_BYTES as usize + 1];
    assert!(parse_document(&huge, None).unwrap_err().contains("more than"));
}

#[test]
fn entries_are_judged_by_their_headers() {
    use layers::{act, Act};
    use tar::EntryType as T;
    let p = |s: &str| PathBuf::from(s);
    assert_eq!(act(T::Regular, Path::new("./etc/passwd")).unwrap(), Some(Act::Write(p("etc/passwd"))));
    assert_eq!(act(T::Directory, Path::new("./")).unwrap(), Some(Act::Root));
    assert_eq!(act(T::Regular, Path::new("etc/.wh.passwd")).unwrap(), Some(Act::Whiteout(p("etc/passwd"))));
    assert_eq!(act(T::Regular, Path::new(".wh.etc")).unwrap(), Some(Act::Whiteout(p("etc"))));
    assert_eq!(act(T::Regular, Path::new("opt/.wh..wh..opq")).unwrap(), Some(Act::Opaque(p("opt"))));
    assert_eq!(act(T::XGlobalHeader, Path::new("pax_global_header")).unwrap(), None);
    for (kind, path, why) in [
        (T::Regular, "../etc/passwd", "leaves the image's root"),
        (T::Regular, "a/../../b", "leaves the image's root"),
        (T::Char, "dev/null", "a device"),
        (T::Block, "dev/sda", "a device"),
        (T::Fifo, "run/pipe", "a pipe"),
        (T::GNUSparse, "big", "a sparse file"),
        (T::Continuous, "c", "tar type"),
        (T::Regular, ".", "replace the image's root"),
        (T::Directory, "x/.wh.y", "not a plain file"),
        (T::Regular, "x/.wh..wh.plnk", "a whiteout of a kind"),
        (T::Regular, "x/.wh.", "names no file"),
    ] {
        let err = act(kind, Path::new(path)).unwrap_err();
        assert!(err.contains(why), "{path}: {err}");
    }
    #[cfg(unix)]
    assert!(act(T::Regular, Path::new("/etc/passwd")).unwrap_err().contains("absolute"));
}

#[cfg(unix)]
#[test]
fn an_ext4_image_has_room_for_its_files_and_a_quarter_more() {
    let f = Footprint { bytes: 400 << 20, inodes: 10_000 };
    assert_eq!(f.sized(), (564, 16_596));
    assert_eq!(Footprint::default().sized(), (64, 4096));
}

#[test]
fn records_name_the_image_by_its_whole_digest() {
    let d = Digest::parse(&digest()).unwrap();
    assert_eq!(image_name(&d, "folder"), format!("oci-{HEX}"));
    assert_eq!(image_name(&d, "ext4"), format!("oci-{HEX}.ext4"));
}

#[cfg(unix)]
mod unpack {
    use std::fs;
    use std::io::Write;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::PathBuf;

    use super::super::*;

    struct Dirs {
        base: PathBuf,
        root: PathBuf,
        outside: PathBuf,
    }

    impl Drop for Dirs {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.base);
        }
    }

    fn dirs(name: &str) -> Dirs {
        let base = std::env::temp_dir().join(format!("ai-host-oci-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let outside = base.join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("file"), "outside").unwrap();
        Dirs { root: base.join("root"), outside, base }
    }

    /// An entry written field by field, so a path the tar crate's own
    /// builder would refuse goes in as it is.
    fn raw(b: &mut tar::Builder<Vec<u8>>, kind: tar::EntryType, name: &str, link: &str, data: &[u8], mode: u32) {
        let mut h = tar::Header::new_ustar();
        {
            let u = h.as_ustar_mut().unwrap();
            u.name[..name.len()].copy_from_slice(name.as_bytes());
            u.linkname[..link.len()].copy_from_slice(link.as_bytes());
        }
        h.set_entry_type(kind);
        h.set_mode(mode);
        h.set_size(data.len() as u64);
        h.set_mtime(1_000_000_000);
        h.set_uid(0);
        h.set_gid(0);
        h.set_cksum();
        b.append(&h, data).unwrap();
    }

    enum E<'a> {
        Dir(&'a str),
        File(&'a str, &'a str),
        Mode(&'a str, &'a str, u32),
        Link(&'a str, &'a str),
        Hard(&'a str, &'a str),
        Kind(tar::EntryType, &'a str),
    }

    fn tar_of(entries: &[E<'_>]) -> Vec<u8> {
        let mut b = tar::Builder::new(Vec::new());
        for e in entries {
            match e {
                E::Dir(n) => raw(&mut b, tar::EntryType::Directory, n, "", b"", 0o755),
                E::File(n, d) => raw(&mut b, tar::EntryType::Regular, n, "", d.as_bytes(), 0o644),
                E::Mode(n, d, m) => raw(&mut b, tar::EntryType::Regular, n, "", d.as_bytes(), *m),
                E::Link(n, to) => raw(&mut b, tar::EntryType::Symlink, n, to, b"", 0o777),
                E::Hard(n, to) => raw(&mut b, tar::EntryType::Link, n, to, b"", 0o644),
                E::Kind(k, n) => raw(&mut b, *k, n, "", b"", 0o644),
            }
        }
        b.into_inner().unwrap()
    }

    fn layer(d: &Dirs, n: usize, entries: &[E<'_>]) -> LayerFile {
        let path = d.base.join(format!("layer{n}.tar"));
        fs::write(&path, tar_of(entries)).unwrap();
        LayerFile { path, compression: Compression::None }
    }

    fn gzip(d: &Dirs, n: usize, bytes: &[u8]) -> LayerFile {
        let path = d.base.join(format!("layer{n}.tar.gz"));
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(bytes).unwrap();
        fs::write(&path, gz.finish().unwrap()).unwrap();
        LayerFile { path, compression: Compression::Gzip }
    }

    fn limits() -> ImportLimits {
        ImportLimits::from_disk(64 << 20)
    }

    fn untouched(d: &Dirs) {
        let names: Vec<_> = fs::read_dir(&d.outside).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, vec![std::ffi::OsString::from("file")], "something was written outside the root");
        assert_eq!(fs::read_to_string(d.outside.join("file")).unwrap(), "outside");
    }

    fn fails(d: &Dirs, layers: &[LayerFile], why: &str) {
        let err = layers::unpack(layers, &d.root, false, &limits()).unwrap_err().to_string();
        assert!(err.contains(why), "expected {why:?}, got {err:?}");
        untouched(d);
    }

    #[test]
    fn layers_stack_with_whiteouts_and_opaque_folders() {
        let d = dirs("stack");
        let one = layer(
            &d,
            1,
            &[
                E::Dir("./"),
                E::Dir("etc/"),
                E::File("etc/os-release", "one"),
                E::File("etc/keep", "keep"),
                E::Dir("bin/"),
                E::Mode("bin/busybox", "#!", 0o4755),
                E::Link("bin/sh", "busybox"),
                E::Hard("bin/ls", "bin/busybox"),
                E::Dir("opt/"),
                E::File("opt/a", "a"),
                E::Dir("opt/sub/"),
                E::File("opt/sub/b", "b"),
                E::File("was-file", "f"),
                E::Dir("was-dir/"),
                E::File("was-dir/x", "x"),
            ],
        );
        let two = layer(
            &d,
            2,
            &[
                E::File("etc/.wh.os-release", ""),
                E::File("etc/new", "two"),
                // A file the layer writes before its opaque marker stays.
                E::File("opt/c", "c"),
                E::File("opt/.wh..wh..opq", ""),
                E::Dir("was-file/"),
                E::File("was-file/inside", "i"),
                E::File("was-dir", "now a file"),
            ],
        );
        let done = layers::unpack(&[one, two], &d.root, false, &limits()).unwrap();
        let r = &d.root;
        assert!(!r.join("etc/os-release").exists());
        assert_eq!(fs::read_to_string(r.join("etc/keep")).unwrap(), "keep");
        assert_eq!(fs::read_to_string(r.join("etc/new")).unwrap(), "two");
        let opt: Vec<_> = fs::read_dir(r.join("opt")).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(opt, vec![std::ffi::OsString::from("c")]);
        assert_eq!(fs::read_link(r.join("bin/sh")).unwrap(), PathBuf::from("busybox"));
        let busybox = fs::metadata(r.join("bin/busybox")).unwrap();
        assert_eq!(busybox.permissions().mode() & 0o7777, 0o755, "the setuid bit is dropped");
        assert_eq!(busybox.ino(), fs::metadata(r.join("bin/ls")).unwrap().ino(), "a hard link");
        assert_eq!(fs::read_to_string(r.join("was-file/inside")).unwrap(), "i");
        assert_eq!(fs::read_to_string(r.join("was-dir")).unwrap(), "now a file");
        assert_eq!(
            fs::metadata(r.join("etc")).unwrap().modified().unwrap(),
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000)
        );
        // 15 in the first layer and 7 in the second, the root, the whiteout
        // and the opaque marker among them.
        assert_eq!(done.entries, 22);
        untouched(&d);
    }

    #[test]
    fn a_path_out_of_the_root_fails_the_image() {
        let d = dirs("dotdot");
        fails(&d, &[layer(&d, 1, &[E::File("../outside/evil", "x")])], "leaves the image's root");
        let d = dirs("dotdot-deep");
        fails(&d, &[layer(&d, 1, &[E::Dir("a/"), E::File("a/../../outside/evil", "x")])], "leaves the image's root");
        let d = dirs("absolute");
        let abs = format!("{}/evil", d.outside.display());
        fails(&d, &[layer(&d, 1, &[E::File(&abs, "x")])], "absolute path");
    }

    #[test]
    fn nothing_is_written_through_a_symlink() {
        let out = |d: &Dirs| d.outside.display().to_string();
        // In the same layer.
        let d = dirs("link-same");
        let o = out(&d);
        fails(&d, &[layer(&d, 1, &[E::Link("escape", &o), E::File("escape/evil", "x")])], "under the symlink");
        // In a later layer, through a relative link.
        let d = dirs("link-later");
        let one = layer(&d, 1, &[E::Link("escape", "../outside")]);
        let two = layer(&d, 2, &[E::Dir("escape/"), E::File("escape/evil", "x")]);
        // The folder entry replaces the link, so the file lands inside.
        layers::unpack(&[one, two], &d.root, false, &limits()).unwrap();
        assert!(d.root.join("escape").is_dir() && d.root.join("escape/evil").is_file());
        untouched(&d);
        // A later layer with no folder entry fails.
        let d = dirs("link-later-bare");
        let one = layer(&d, 1, &[E::Link("escape", "../outside")]);
        let two = layer(&d, 2, &[E::File("escape/evil", "x")]);
        fails(&d, &[one, two], "under the symlink");
        // A file over a link replaces the link and never writes its target.
        let d = dirs("link-replaced");
        let target = format!("{}/file", out(&d));
        let one = layer(&d, 1, &[E::Link("x", &target)]);
        let two = layer(&d, 2, &[E::File("x", "inside")]);
        layers::unpack(&[one, two], &d.root, false, &limits()).unwrap();
        assert_eq!(fs::read_to_string(d.root.join("x")).unwrap(), "inside");
        assert!(!fs::symlink_metadata(d.root.join("x")).unwrap().file_type().is_symlink());
        untouched(&d);
        // Whiteouts under a link.
        let d = dirs("link-whiteout");
        let o = out(&d);
        let one = layer(&d, 1, &[E::Link("d", &o)]);
        let two = layer(&d, 2, &[E::File("d/.wh.file", "")]);
        fails(&d, &[one, two], "under the symlink");
        // An opaque marker in a link a layer below made clears nothing,
        // since the link is no folder, and writes nothing through it.
        let d = dirs("link-opaque");
        let o = out(&d);
        let one = layer(&d, 1, &[E::Link("d", &o)]);
        let two = layer(&d, 2, &[E::File("d/.wh..wh..opq", "")]);
        layers::unpack(&[one, two], &d.root, false, &limits()).unwrap();
        assert!(fs::symlink_metadata(d.root.join("d")).unwrap().file_type().is_symlink());
        untouched(&d);
        // An entry under it in the same layer still fails.
        let d = dirs("link-opaque-entry");
        let o = out(&d);
        let one = layer(&d, 1, &[E::Link("d", &o)]);
        let two = layer(&d, 2, &[E::File("d/.wh..wh..opq", ""), E::File("d/evil", "x")]);
        fails(&d, &[one, two], "under the symlink");
    }

    #[test]
    fn an_opaque_folder_replaces_a_lower_file() {
        let d = dirs("opaque-over-file");
        let one = layer(&d, 1, &[E::File("d", "a file")]);
        let two = layer(&d, 2, &[E::Dir("d/"), E::File("d/.wh..wh..opq", ""), E::File("d/x", "x")]);
        layers::unpack(&[one, two], &d.root, false, &limits()).unwrap();
        assert_eq!(fs::read_to_string(d.root.join("d/x")).unwrap(), "x");
        untouched(&d);
    }

    #[test]
    fn hard_links_stay_in_the_root() {
        let d = dirs("hard-dotdot");
        fails(&d, &[layer(&d, 1, &[E::Hard("h", "../outside/file")])], "leaves the image's root");
        let d = dirs("hard-absolute");
        let abs = format!("{}/file", d.outside.display());
        fails(&d, &[layer(&d, 1, &[E::Hard("h", &abs)])], "absolute path");
        let d = dirs("hard-through-link");
        let o = d.outside.display().to_string();
        fails(&d, &[layer(&d, 1, &[E::Link("s", &o), E::Hard("h", "s/file")])], "under the symlink");
        let d = dirs("hard-missing");
        fails(&d, &[layer(&d, 1, &[E::Hard("h", "nothing")])], "no file in the image");
        let d = dirs("hard-dir");
        fails(&d, &[layer(&d, 1, &[E::Dir("a/"), E::Hard("h", "a")])], "no file in the image");
        let d = dirs("hard-root");
        fails(&d, &[layer(&d, 1, &[E::Hard("h", "./")])], "names the image's root");
    }

    #[test]
    fn devices_pipes_and_strange_whiteouts_fail_the_image() {
        for (n, kind, why) in [
            (1, tar::EntryType::Char, "a device"),
            (2, tar::EntryType::Block, "a device"),
            (3, tar::EntryType::Fifo, "a pipe"),
        ] {
            let d = dirs(&format!("kind-{n}"));
            fails(&d, &[layer(&d, 1, &[E::File("ok", "ok"), E::Kind(kind, "dev/x")])], why);
            // The first pass refuses before the layer writes anything.
            assert!(!d.root.join("ok").exists());
        }
        let d = dirs("plnk");
        fails(&d, &[layer(&d, 1, &[E::Dir(".wh..wh.plnk/")])], "a whiteout of a kind");
    }

    /// A gzip layer of one file of `bytes` zeros, written as it is
    /// compressed.
    fn zeros(d: &Dirs, bytes: u64) -> LayerFile {
        let path = d.base.join("zeros.tar.gz");
        let gz = flate2::write::GzEncoder::new(fs::File::create(&path).unwrap(), flate2::Compression::fast());
        let mut b = tar::Builder::new(gz);
        let mut h = tar::Header::new_ustar();
        h.set_path("zeros").unwrap();
        h.set_entry_type(tar::EntryType::Regular);
        h.set_mode(0o644);
        h.set_size(bytes);
        h.set_cksum();
        b.append(&h, std::io::Read::take(std::io::repeat(0), bytes)).unwrap();
        b.into_inner().unwrap().finish().unwrap();
        LayerFile { path, compression: Compression::Gzip }
    }

    #[test]
    fn a_layer_that_decompresses_past_the_limit_stops() {
        // A workspace of 256 KiB gives a checkpoint at most 64.5 MiB, and
        // the layers' tars the same.
        let small = ImportLimits { max_bytes: 256 << 10 };
        assert_eq!(small.max_tar_bytes(), (512 << 10) + (64 << 20));
        // One small file, then 80 MiB of zeros after the tar's end, which
        // no header counts and the decompressed bytes' limit stops.
        let d = dirs("bomb");
        let path = d.base.join("bomb.tar.gz");
        let mut gz = flate2::write::GzEncoder::new(fs::File::create(&path).unwrap(), flate2::Compression::fast());
        std::io::Write::write_all(&mut gz, &tar_of(&[E::File("small", "x")])).unwrap();
        std::io::copy(&mut std::io::Read::take(std::io::repeat(0), 80 << 20), &mut gz).unwrap();
        gz.finish().unwrap();
        assert!(fs::metadata(&path).unwrap().len() < 1 << 20, "80 MiB of zeros compress to under 1 MiB");
        let bomb = LayerFile { path, compression: Compression::Gzip };
        let err = layers::unpack(&[bomb], &d.root, false, &small).unwrap_err().to_string();
        assert!(err.contains("decompress to more than"), "{err}");
        assert!(!d.root.join("small").exists(), "the first pass refuses before anything is written");
        // A file whose header says more than the files' limit stops at its
        // header.
        let d = dirs("bomb-header");
        let err = layers::unpack(&[zeros(&d, 80 << 20)], &d.root, false, &small).unwrap_err().to_string();
        assert!(err.contains("bytes of files"), "{err}");
        // Under the limit for decompressed bytes, over it for files.
        let d = dirs("files-limit");
        let big = zeros(&d, 2 << 20);
        let err = layers::unpack(&[big], &d.root, false, &ImportLimits { max_bytes: 1 << 20 }).unwrap_err().to_string();
        assert!(err.contains("bytes of files"), "{err}");
        assert!(!d.root.join("zeros").exists(), "the first pass refuses before anything is written");
    }

    #[test]
    fn whiteouts_count_against_the_entries_limit() {
        // 65,537 whiteouts, one past the least limit, in a few hundred KiB.
        let d = dirs("many-whiteouts");
        let path = d.base.join("whiteouts.tar.gz");
        let gz = flate2::write::GzEncoder::new(fs::File::create(&path).unwrap(), flate2::Compression::fast());
        let mut b = tar::Builder::new(gz);
        for i in 0..65_537u32 {
            let mut h = tar::Header::new_ustar();
            h.set_entry_type(tar::EntryType::Regular);
            h.set_mode(0o644);
            h.set_size(0);
            b.append_data(&mut h, format!(".wh.f{i}"), std::io::empty()).unwrap();
        }
        b.into_inner().unwrap().finish().unwrap();
        let small = ImportLimits { max_bytes: 256 << 10 };
        assert_eq!(small.max_entries(), 65_536);
        let layer = LayerFile { path, compression: Compression::Gzip };
        let err = layers::unpack(&[layer], &d.root, false, &small).unwrap_err().to_string();
        assert!(err.contains("more than 65536 entries"), "{err}");
    }

    #[test]
    fn an_import_without_root_is_refused() {
        if keeps_owners() {
            return;
        }
        let d = dirs("no-root");
        let mut record = OciRecord {
            reference: format!("docker.io/library/x@sha256:{}", "3".repeat(64)),
            digest: format!("sha256:{}", "3".repeat(64)),
            manifest: format!("sha256:{}", "3".repeat(64)),
            platform: "linux/amd64".into(),
            layers: vec![],
            bytes: 0,
            entries: 0,
        };
        let images = d.base.join("images");
        let layer = layer(&d, 1, &[E::File("etc", "x")]);
        let err = import(&images, "folder", &mut record, &[layer], &limits(), Owners::Required).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied, "{err}");
        assert!(!images.join(format!("oci-{}", "3".repeat(64))).exists());
    }

    #[test]
    fn gzip_and_zstd_layers_unpack() {
        let d = dirs("compressed");
        let one = gzip(&d, 1, &tar_of(&[E::Dir("etc/"), E::File("etc/a", "gzip")]));
        let two_tar = tar_of(&[E::File("etc/b", "zstd")]);
        // Two frames, with a skippable frame between them, as some tools
        // write.
        let half = two_tar.len() / 2;
        let mut zst = ruzstd::encoding::compress_to_vec(&two_tar[..half], ruzstd::encoding::CompressionLevel::Fastest);
        zst.extend_from_slice(&0x184d_2a53u32.to_le_bytes());
        zst.extend_from_slice(&3u32.to_le_bytes());
        zst.extend_from_slice(b"toc");
        zst.extend(ruzstd::encoding::compress_to_vec(&two_tar[half..], ruzstd::encoding::CompressionLevel::Fastest));
        let path = d.base.join("layer2.tar.zst");
        fs::write(&path, zst).unwrap();
        let two = LayerFile { path, compression: Compression::Zstd };
        layers::unpack(&[one, two], &d.root, false, &limits()).unwrap();
        assert_eq!(fs::read_to_string(d.root.join("etc/a")).unwrap(), "gzip");
        assert_eq!(fs::read_to_string(d.root.join("etc/b")).unwrap(), "zstd");
    }

    #[test]
    fn the_init_path_is_followed_inside_the_root() {
        let d = dirs("resolve");
        let r = &d.root;
        fs::create_dir_all(r.join("usr/sbin")).unwrap();
        std::os::unix::fs::symlink("usr/sbin", r.join("sbin")).unwrap();
        assert_eq!(resolve_in_root(r, VM_INIT).unwrap(), PathBuf::from("usr/sbin/ai6529-init"));
        fs::remove_file(r.join("sbin")).unwrap();
        std::os::unix::fs::symlink("/usr/sbin", r.join("sbin")).unwrap();
        assert_eq!(resolve_in_root(r, VM_INIT).unwrap(), PathBuf::from("usr/sbin/ai6529-init"));
        // A link that climbs out stops at the root.
        fs::remove_file(r.join("sbin")).unwrap();
        std::os::unix::fs::symlink("../../../../../..", r.join("sbin")).unwrap();
        assert_eq!(resolve_in_root(r, VM_INIT).unwrap(), PathBuf::from("ai6529-init"));
        // A missing folder is made.
        fs::remove_file(r.join("sbin")).unwrap();
        assert_eq!(resolve_in_root(r, VM_INIT).unwrap(), PathBuf::from("sbin/ai6529-init"));
        assert!(r.join("sbin").is_dir());
        // A link where the init goes is replaced, and its target kept.
        fs::create_dir_all(r.join("bin")).unwrap();
        fs::write(r.join("bin/sh"), "the image's shell").unwrap();
        std::os::unix::fs::symlink("/bin/sh", r.join("sbin/ai6529-init")).unwrap();
        assert_eq!(resolve_in_root(r, VM_INIT).unwrap(), PathBuf::from("sbin/ai6529-init"));
        fs::write(d.base.join("init"), b"\x7fELF").unwrap();
        add_vm_files(r, &d.base.join("init"), false).unwrap();
        assert_eq!(fs::read(r.join("sbin/ai6529-init")).unwrap(), b"\x7fELF");
        assert_eq!(fs::read_to_string(r.join("bin/sh")).unwrap(), "the image's shell");
        assert!(r.join("proc").is_dir() && r.join("workspace").is_dir());
        // A loop of links fails.
        fs::remove_dir_all(r.join("sbin")).unwrap();
        std::os::unix::fs::symlink("sbin", r.join("sbin")).unwrap();
        assert!(resolve_in_root(r, VM_INIT).unwrap_err().to_string().contains("more than 40 links"));
        untouched(&d);
    }

    #[test]
    fn an_import_is_renamed_into_place_whole_or_not_at_all() {
        let d = dirs("import");
        let images = d.base.join("images");
        let mut record = OciRecord {
            reference: format!("docker.io/library/x@sha256:{}", "1".repeat(64)),
            digest: format!("sha256:{}", "1".repeat(64)),
            manifest: format!("sha256:{}", "2".repeat(64)),
            platform: "linux/amd64".into(),
            layers: vec![],
            bytes: 0,
            entries: 0,
        };
        let bad = layer(&d, 1, &[E::File("ok", "ok"), E::Kind(tar::EntryType::Fifo, "p")]);
        assert!(import_folder(&images, &mut record, &[bad], false, &limits()).is_err());
        assert_eq!(fs::read_dir(&images).unwrap().count(), 0, "nothing is left after a failed import");
        let good = layer(&d, 2, &[E::Dir("etc/"), E::File("etc/hostname", "x")]);
        let name = import_folder(&images, &mut record, std::slice::from_ref(&good), false, &limits()).unwrap();
        assert_eq!(name, format!("oci-{}", "1".repeat(64)));
        assert!(images.join(&name).join("workspace").is_dir());
        let (found, kept) = find(&images, &Digest::parse(&record.digest).unwrap(), "folder").unwrap();
        assert_eq!((found.as_str(), kept.entries), (name.as_str(), 2));
        // A second import of the same digest keeps the first.
        assert_eq!(import_folder(&images, &mut record, &[good], false, &limits()).unwrap(), name);
        let names: Vec<_> = fs::read_dir(&images).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names.len(), 2, "the image and its record: {names:?}");
    }
}
