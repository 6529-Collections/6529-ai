# Third-party notices for the Linux guest

VM and hosting sessions on a Mac and on Windows each boot a Linux guest:
a Linux kernel and a Debian 13 image whose init is `ai6529-init`, 6529
AI's own program. On Linux, Firecracker sessions boot it too when the
config names no kernel of its own. Each part of the guest has a license
of its own, and anyone who uses the guest, passes it on or checks it
needs them.

The guest is no part of the app packages, which carry only 6529 AI's own
code under the Apache License 2.0 and the separate programs that
[NOTICE](../NOTICE) lists. 6529 publishes the guest on IPFS as a download
of its own, with the source of everything in it in the same folder. The
app downloads the archive for its processor the first time sessions are
turned on, after the Provider screen says what it is and asks.

## Where it is published

One IPFS folder holds both archives and their source. Its CID, and each
archive's CID, SHA-256 and size, are in
[pins/guest.tsv](../pins/guest.tsv): the rows `guest-folder`,
`6529-ai-guest-x86_64.tar.zst` and `6529-ai-guest-arm64.tar.zst`. Any
IPFS node or gateway serves it by that CID, and 6529's IPFS origin keeps
it pinned. The folder holds:

| File | What it is |
| --- | --- |
| `6529-ai-guest-x86_64.tar.zst` | The guest for Windows and Linux: `vmlinux`, `rootfs.ext4` and `manifest.txt` in a tar compressed with zstd |
| `6529-ai-guest-arm64.tar.zst` | The guest for a Mac with Apple silicon: `Image`, `rootfs.ext4` and `manifest.txt` |
| `LICENSES.txt` | Each Debian package in the images and its licenses, as the table below lists them |
| `README.txt` | What the folder holds, and how to check it |
| `SHA256SUMS` | The SHA-256 of every other file in the folder |
| `source/` | The source of both archives, and how to rebuild them: `source/README.txt` |

`source/` holds:

- the kernel's source archive from kernel.org, the Firecracker configs
  its config starts from, and each kernel's whole config;
- each Debian source package, from the snapshot.debian.org snapshot the
  images were built from;
- the build scripts, with the pins they read;
- the license texts.

[deploy/guest/source.sh](../deploy/guest/source.sh) puts the folder
together, and [BUILDING.md](BUILDING.md) says how to build the guest.

## What it holds

| Part | License | Its source in the folder |
| --- | --- | --- |
| Linux 6.18.63, the kernel | GPL-2.0-only, with the Linux syscall note | `source/linux/` |
| 133 Debian 13 packages, built by Debian from 85 source packages | Each package's own, below | `source/debian/` |
| `ai6529-init`, the image's init | Apache-2.0 | `crates/ai-guest` in this repository |

The x86_64 kernel is built from Firecracker's x86_64 guest config, and
the arm64 kernel from its aarch64 guest config with the devices Apple's
Virtualization framework gives a VM. Both images hold the same Debian
packages. Each image also holds each package's full copyright notice, in
`/usr/share/doc/<package>/copyright`, and `source/licenses/copyright/`
holds the same files.

## The Debian packages

Each package's licenses below come from the `License:` fields of its
copyright file, in Debian's machine-readable format. A package whose
licenses run long shows the first six. `libgcc-s1`, `libstdc++6`,
`libncursesw6` and `libpython3.13-stdlib` have no copyright file of
their own: each shares that of a package below built from the same
source package, so the table lists the other 129. Its copyright file names them
all, and says which files each covers. Both images hold the same
versions, except grep, which Debian rebuilt for arm64.

| Package | Version | Licenses |
| --- | --- | --- |
| `apt` | 3.0.4 | GPL-2+, curl, BSD-3-clause, Expat, GPL-2 |
| `base-files` | 13.8+deb13u7 | GPL-2+, verbatim |
| `base-passwd` | 3.6.7 | GPL-2, public-domain |
| `bash` | 5.2.37-2+b10 | GPL-3+, GPL-3+ with Bison exception, GPL-2+, GFDL-NIV-1.3, Latex2e, BSD-4-clause-UC and 2 more |
| `bsdutils` | 1:2.41.5-0+deb13u1 | GPL-2+, GPL-2, GPL-3+, LGPL-2.1+, public-domain, BSD-4-clause and 8 more |
| `ca-certificates` | 20250419+deb13u1 | GPL-2+, MPL-2.0 |
| `coreutils` | 9.7-3 | GPL-3+, BSD-4-clause-UC, ISC, FSFULLR, GFDL-NIV-1.3 |
| `curl` | 8.14.1-2+deb13u7 | curl, OLDAP-2.8, ISC, GPL-2+ with Autoconf-data exception, GPL-3+ with Autoconf-data exception, GPL-2+ with Libtool exception and 5 more |
| `dash` | 0.5.12-12 | BSD-3-Clause, public-domain, GPL-2+, BSD-3-clause |
| `debconf` | 1.5.91 | BSD-2-clause |
| `debian-archive-keyring` | 2025.1 | Not in Debian's machine-readable form; see its copyright file |
| `debianutils` | 5.23.2 | GPL-2+, public-domain, SMAIL-GPL |
| `diffutils` | 1:3.10-4 | GPL-3+, FSFULLR, LGPL-2.1+, GPL-3+ with autoconf exception, GPL-3+ with texinfo exception, LGPL-2.0+ and 6 more |
| `dpkg` | 1.22.22 | GPL-2+, public-domain-s-s-d |
| `e2fsprogs` | 1.47.2-3+b12 | GPL-2, GPL-2+, 0BSD, Expat, BSD-3-Clause-Variant, BSD-3-Clause and 9 more |
| `findutils` | 4.10.0-3 | GFDL-NIV-1.3+, GPL-3+, FSFAP, GPL-2+ with Autoconf-data exception, GPL-3+ with Autoconf-data exception, FSFULLR and 13 more |
| `gcc-14-base` | 14.2.0-19 | Not in Debian's machine-readable form; see its copyright file |
| `git` | 1:2.47.3-0+deb13u1 | GPL-2, BSD-3-clause, Zlib, LGPL-2.1+, EDL-1.0, GPL-2+ and 9 more |
| `git-man` | 1:2.47.3-0+deb13u1 | GPL-2, BSD-3-clause, Zlib, LGPL-2.1+, EDL-1.0, GPL-2+ and 9 more |
| `grep` | 3.11-4 on x86_64, 3.11-4+b1 on arm64 | GPL-3+ |
| `gzip` | 1.13-1+deb13u1 | GPL-3+, GFDL-1.3+-no-invariant, FSF-manpages |
| `hostname` | 3.25 | GPL-2 |
| `init-system-helpers` | 1.69~deb13u1 | BSD-3-clause, GPL-2+ |
| `libacl1` | 2.3.2-2+b1 | GPL-2+, LGPL-2+ |
| `libapt-pkg7.0` | 3.0.4 | GPL-2+, curl, BSD-3-clause, Expat, GPL-2 |
| `libattr1` | 1:2.5.2-3 | GPL-2+, LGPL-2+ |
| `libaudit-common` | 1:4.0.2-2+deb13u1 | GPL-2, LGPL-2.1 |
| `libaudit1` | 1:4.0.2-2+deb13u1 | GPL-2, LGPL-2.1 |
| `libblkid1` | 2.41.5-0+deb13u1 | GPL-2+, GPL-2, GPL-3+, LGPL-2.1+, public-domain, BSD-4-clause and 8 more |
| `libbrotli1` | 1.1.0-2+deb13u1 | MIT |
| `libbsd0` | 0.12.2-2 | BSD-3-clause, BSD-3-clause-Regents, BSD-2-clause-NetBSD, BSD-3-clause-author, BSD-3-clause-John-Birrell, BSD-5-clause-Peter-Wemm and 8 more |
| `libbz2-1.0` | 1.0.8-6 | BSD-variant, GPL-2 |
| `libc-bin` | 2.41-12+deb13u4 | LGPL-2.1+, LGPL-2+, LGPL-2.1+-with-link-exception, LGPL-3+, GPL-2+, GPL-2+-with-link-exception and 22 more |
| `libc6` | 2.41-12+deb13u4 | LGPL-2.1+, LGPL-2+, LGPL-2.1+-with-link-exception, LGPL-3+, GPL-2+, GPL-2+-with-link-exception and 22 more |
| `libcap-ng0` | 0.8.5-4+b1 | LGPL-2.1+, GPL-2+, GPL-3 |
| `libcap2` | 1:2.75-10+deb13u1+b3 | BSD-3-clause, GPL-2, GPL-2+ |
| `libcom-err2` | 1.47.2-3+b12 | GPL-2, GPL-2+, 0BSD, Expat, BSD-3-Clause-Variant, BSD-3-Clause and 9 more |
| `libcrypt1` | 1:4.4.38-1 | Not in Debian's machine-readable form; see its copyright file |
| `libcurl3t64-gnutls` | 8.14.1-2+deb13u7 | curl, OLDAP-2.8, ISC, GPL-2+ with Autoconf-data exception, GPL-3+ with Autoconf-data exception, GPL-2+ with Libtool exception and 5 more |
| `libcurl4t64` | 8.14.1-2+deb13u7 | curl, OLDAP-2.8, ISC, GPL-2+ with Autoconf-data exception, GPL-3+ with Autoconf-data exception, GPL-2+ with Libtool exception and 5 more |
| `libdb5.3t64` | 5.3.28+dfsg2-9 | Sleepycat, BSD-3-clause, Ms-PL, GPL, Artistic, X11 and 5 more |
| `libdebconfclient0` | 0.280 | BSD-2-Clause, GPL-2+, BSD-2-clause |
| `liberror-perl` | 0.17030-1 | Artistic, GPL-1+, MIT/X11 |
| `libexpat1` | 2.9.0-1~deb13u1 | MIT |
| `libext2fs2t64` | 1.47.2-3+b12 | GPL-2, GPL-2+, 0BSD, Expat, BSD-3-Clause-Variant, BSD-3-Clause and 9 more |
| `libffi8` | 3.4.8-2 | Expat, X11, GPL-2+, GPL-3+, MPL-1.1, LGPL-2.1+ and 2 more |
| `libgdbm-compat4t64` | 1.24-2 | GPL-3+, GPL-2+, GFDL-NIV-1.3+ |
| `libgdbm6t64` | 1.24-2 | GPL-3+, GPL-2+, GFDL-NIV-1.3+ |
| `libgmp10` | 2:6.3.0+dfsg-3 | GPL-2+, LGPL-3+, GPL-3+, GPL-3+ with Bison exception |
| `libgnutls30t64` | 3.8.9-3+deb13u4 | Not in Debian's machine-readable form; see its copyright file |
| `libgssapi-krb5-2` | 1.21.3-5+deb13u1 | Not in Debian's machine-readable form; see its copyright file |
| `libhogweed6t64` | 3.10.1-1 | LGPL-3+, GPL-2+, LGPL-2+, Expat, GPL-3+ with Autoconf exception, public-domain and 2 more |
| `libidn2-0` | 2.3.8-2 | GPL-3+, LGPL-3+, GPL-2+, Expat, Unicode |
| `libk5crypto3` | 1.21.3-5+deb13u1 | Not in Debian's machine-readable form; see its copyright file |
| `libkeyutils1` | 1.6.3-6 | GPL-2+, LGPL-2+ |
| `libkrb5-3` | 1.21.3-5+deb13u1 | Not in Debian's machine-readable form; see its copyright file |
| `libkrb5support0` | 1.21.3-5+deb13u1 | Not in Debian's machine-readable form; see its copyright file |
| `liblastlog2-2` | 2.41.5-0+deb13u1 | GPL-2+, GPL-2, GPL-3+, LGPL-2.1+, public-domain, BSD-4-clause and 8 more |
| `libldap2` | 2.6.10+dfsg-1 | OpenLDAP-2.8, FSF-unlimited, GPL-2+ with Autoconf exception, GPL-3+ with Autoconf exception, GPL-2+ with Libtool exception, GPL-3+ with Libtool exception and 16 more |
| `liblz4-1` | 1.10.0-4 | GPL-2+, BSD-2-clause |
| `liblzma5` | 5.8.1-1+deb13u2 | 0BSD, GPL-2+, LGPL-2.1+, FSFULLR, GPL-3.0-or-later-WITH-Autoconf-exception-macro, none and 5 more |
| `libmd0` | 1.1.0-2+b1 | BSD-3-clause, BSD-3-clause-Aaron-D-Gifford, BSD-2-clause, BSD-2-clause-NetBSD, ISC, Beerware and 3 more |
| `libmount1` | 2.41.5-0+deb13u1 | GPL-2+, GPL-2, GPL-3+, LGPL-2.1+, public-domain, BSD-4-clause and 8 more |
| `libnettle8t64` | 3.10.1-1 | LGPL-3+, GPL-2+, LGPL-2+, Expat, GPL-3+ with Autoconf exception, public-domain and 2 more |
| `libnghttp2-14` | 1.64.0-1.1+deb13u1 | Expat, all-permissive, GPL-3+ with autoconf exception, MIT, BSD-2-clause |
| `libnghttp3-9` | 1.8.0-1 | MIT, FSFULLR, GPL-3+ with Autoconf generic exception, FSFUL, GPL-2+ with Autoconf generic exception, FSFAP and 2 more |
| `libngtcp2-16` | 1.11.0-1+deb13u1 | MIT, FSFULLR, GPL-3+ with Autoconf generic exception, FSFUL, GPL-2+ with Autoconf generic exception, FSFAP and 2 more |
| `libngtcp2-crypto-gnutls8` | 1.11.0-1+deb13u1 | MIT, FSFULLR, GPL-3+ with Autoconf generic exception, FSFUL, GPL-2+ with Autoconf generic exception, FSFAP and 2 more |
| `libp11-kit0` | 0.25.5-3 | BSD-3-clause, FSFULLR, GPL-2+ with Autoconf-data exception, GPL-3+ with Autoconf-data exception, X11, ISC and 5 more |
| `libpam-modules` | 1.7.0-5 | BSD-3-clause, GPL, GPL-2, GPL-2+, GPL-3, GPL-3+ with Bison exception and 4 more |
| `libpam-modules-bin` | 1.7.0-5 | BSD-3-clause, GPL, GPL-2, GPL-2+, GPL-3, GPL-3+ with Bison exception and 4 more |
| `libpam-runtime` | 1.7.0-5 | BSD-3-clause, GPL, GPL-2, GPL-2+, GPL-3, GPL-3+ with Bison exception and 4 more |
| `libpam0g` | 1.7.0-5 | BSD-3-clause, GPL, GPL-2, GPL-2+, GPL-3, GPL-3+ with Bison exception and 4 more |
| `libpcre2-8-0` | 10.46-1~deb13u3 | BSD-3-clause-Cambridge with BINARY LIBRARY-LIKE PACKAGES exception, BSD-3-clause, X11, BSD-2-clause, public-domain |
| `libperl5.40` | 5.40.1-6+deb13u1 | GPL-1+, Artistic, Expat, REGCOMP, and GPL-1+, GPL-3+-WITH-BISON-EXCEPTION and 20 more |
| `libproc2-0` | 2:4.0.4-9 | LGPL-2.1+, LGPL-2.0+, GPL-2.0+ |
| `libpsl5t64` | 0.21.2-1.1+b1 | MIT, gnulib, Chromium |
| `libpython3-stdlib` | 3.13.5-1 | Not in Debian's machine-readable form; see its copyright file |
| `libpython3.13-minimal` | 3.13.5-2+deb13u5 | Not in Debian's machine-readable form; see its copyright file |
| `libreadline8t64` | 8.2-6 | GPL-3+, GPL-2+, GFDL-NIV-1.3+, ISC-no-attribution, GPL-3 |
| `librtmp1` | 2.4+20151223.gitfa8646d.1-2+b5 | Not in Debian's machine-readable form; see its copyright file |
| `libsasl2-2` | 2.1.28+dfsg1-9 | BSD-3-Clause-Attribution, BSD-3-clause, BSD-2-clause, GPL-3+, GPL-3, BSD-4-clause-UC and 10 more |
| `libsasl2-modules-db` | 2.1.28+dfsg1-9 | BSD-3-Clause-Attribution, BSD-3-clause, BSD-2-clause, GPL-3+, GPL-3, BSD-4-clause-UC and 10 more |
| `libseccomp2` | 2.6.0-2 | LGPL-2.1 |
| `libselinux1` | 3.8.1-1 | public-domain, GPL-2 |
| `libsemanage-common` | 3.8.1-1 | LGPL-2.1+, GPL-2 |
| `libsemanage2` | 3.8.1-1 | LGPL-2.1+, GPL-2 |
| `libsepol2` | 3.8.1-1 | LGPL-2.1+, Zlib, GPL-2, GPL-2+ |
| `libsmartcols1` | 2.41.5-0+deb13u1 | GPL-2+, GPL-2, GPL-3+, LGPL-2.1+, public-domain, BSD-4-clause and 8 more |
| `libsqlite3-0` | 3.46.1-7+deb13u2 | public-domain, GPL-2+ |
| `libss2` | 1.47.2-3+b12 | GPL-2, GPL-2+, 0BSD, Expat, BSD-3-Clause-Variant, BSD-3-Clause and 9 more |
| `libssh2-1t64` | 1.11.1-1+deb13u2 | BSD3, ISC |
| `libssl3t64` | 3.5.7-1~deb13u3 | Apache-2.0, Artistic, GPL-1+ |
| `libsystemd0` | 257.13-1~deb13u1 | LGPL-2.1+, CC0-1.0, GPL-2 with Linux-syscall-note exception, Expat, public-domain, GPL-2+ |
| `libtasn1-6` | 4.20.0-2+deb13u1 | Not in Debian's machine-readable form; see its copyright file |
| `libtinfo6` | 6.5+20250216-2 | MIT/X11, X11, BSD-3-clause |
| `libudev1` | 257.13-1~deb13u1 | LGPL-2.1+, CC0-1.0, GPL-2 with Linux-syscall-note exception, Expat, public-domain, GPL-2+ |
| `libunistring5` | 1.3-2 | GPL-3+, LGPL-3+, LGPL-2+, GFDL-1.3+, GFDL-1.2+, LGPL-3 and 15 more |
| `libuuid1` | 2.41.5-0+deb13u1 | GPL-2+, GPL-2, GPL-3+, LGPL-2.1+, public-domain, BSD-4-clause and 8 more |
| `libxxhash0` | 0.8.3-2 | BSD-2-clause, GPL-2+ |
| `libzstd1` | 1.5.7+dfsg-1 | BSD-3-clause, GPL-2, zlib, Expat |
| `login` | 1:4.16.0-2+really2.41.5-0+deb13u1 | GPL-2+, GPL-2, GPL-3+, LGPL-2.1+, public-domain, BSD-4-clause and 8 more |
| `login.defs` | 1:4.17.4-2 | BSD-3-clause, GPL-1, GPL-2+ |
| `logsave` | 1.47.2-3+b12 | GPL-2, GPL-2+, 0BSD, Expat, BSD-3-Clause-Variant, BSD-3-Clause and 9 more |
| `mawk` | 1.3.4.20250131-1 | GPL-2.0-only, X11, CC-BY-3.0 |
| `media-types` | 13.0.0 | ad-hoc |
| `mount` | 2.41.5-0+deb13u1 | GPL-2+, GPL-2, GPL-3+, LGPL-2.1+, public-domain, BSD-4-clause and 8 more |
| `ncurses-base` | 6.5+20250216-2 | MIT/X11, X11, BSD-3-clause |
| `ncurses-bin` | 6.5+20250216-2 | MIT/X11, X11, BSD-3-clause |
| `netbase` | 6.5 | GPL-2 |
| `openssl` | 3.5.7-1~deb13u3 | Apache-2.0, Artistic, GPL-1+ |
| `openssl-provider-legacy` | 3.5.7-1~deb13u3 | Apache-2.0, Artistic, GPL-1+ |
| `passwd` | 1:4.17.4-2 | BSD-3-clause, GPL-1, GPL-2+ |
| `perl` | 5.40.1-6+deb13u1 | GPL-1+, Artistic, Expat, REGCOMP, and GPL-1+, GPL-3+-WITH-BISON-EXCEPTION and 20 more |
| `perl-base` | 5.40.1-6+deb13u1 | GPL-1+, Artistic, Expat, REGCOMP, and GPL-1+, GPL-3+-WITH-BISON-EXCEPTION and 20 more |
| `perl-modules-5.40` | 5.40.1-6+deb13u1 | GPL-1+, Artistic, Expat, REGCOMP, and GPL-1+, GPL-3+-WITH-BISON-EXCEPTION and 20 more |
| `procps` | 2:4.0.4-9 | LGPL-2.1+, LGPL-2.0+, GPL-2.0+ |
| `python3` | 3.13.5-1 | Not in Debian's machine-readable form; see its copyright file |
| `python3-minimal` | 3.13.5-1 | Not in Debian's machine-readable form; see its copyright file |
| `python3.13` | 3.13.5-2+deb13u5 | Not in Debian's machine-readable form; see its copyright file |
| `python3.13-minimal` | 3.13.5-2+deb13u5 | Not in Debian's machine-readable form; see its copyright file |
| `readline-common` | 8.2-6 | GPL-3+, GPL-2+, GFDL-NIV-1.3+, ISC-no-attribution, GPL-3 |
| `sed` | 4.9-2+deb13u1 | GPL-3+, X11, GFDL-NIV-1.3+, ISC, BSD-4-clause-UC, BSL-1 and 1 more |
| `sqv` | 1.3.0-3+b2 | LGPL-2.0-or-later |
| `sysvinit-utils` | 3.14-4 | GPL-2.0+, LGPL-2.1+, GPL-3.0, GPL-2.0 |
| `tar` | 1.35+dfsg-3.1 | GPL-3+, GPL-3+ with Bison exception, LGPL-2.1+, LGPL-3+, GPL-2+ |
| `tzdata` | 2026c-0+deb13u1 | public-domain |
| `util-linux` | 2.41.5-0+deb13u1 | GPL-2+, GPL-2, GPL-3+, LGPL-2.1+, public-domain, BSD-4-clause and 8 more |
| `zlib1g` | 1:1.3.dfsg+really1.3.1-1+deb13u1 | Zlib |
