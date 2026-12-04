//! Which cloud, if any, the machine runs on, from the firmware's DMI strings,
//! and on AWS the instance type from the instance metadata service.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use ai_types::{Cloud, CloudProvider};

use crate::cmd::remaining;

/// The firmware's identity strings. Linux reads them from
/// `/sys/class/dmi/id`, Windows from the registry; empty when unknown.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Dmi {
    pub sys_vendor: String,
    pub product_name: String,
    pub product_version: String,
    pub board_asset_tag: String,
    pub chassis_asset_tag: String,
    pub bios_vendor: String,
    pub bios_version: String,
}

/// Every Azure VM carries this chassis asset tag. Its other strings,
/// "Microsoft Corporation" and "Virtual Machine", are the same as any Hyper-V
/// guest's, so they alone can't tell Azure from a VM in someone's office.
const AZURE_ASSET_TAG: &str = "7783-7084-3265-9085-8269-3286-77";

/// Smaller clouds, by the vendor string their VMs report. Found only so that
/// the internet access suggestion knows it is on a hosted machine.
const OTHER_CLOUD_VENDORS: [&str; 6] = ["DigitalOcean", "Hetzner", "Alibaba Cloud", "Vultr", "Linode", "Scaleway"];

pub(crate) fn classify(dmi: &Dmi) -> Option<CloudProvider> {
    let has = |field: &str, needle: &str| field.to_ascii_lowercase().contains(needle);
    let instance_id_tag = dmi.board_asset_tag.starts_with("i-") && dmi.board_asset_tag.len() > 2;
    if dmi.sys_vendor.trim() == "Amazon EC2"
        || has(&dmi.bios_vendor, "amazon ec2")
        || (instance_id_tag && has(&dmi.sys_vendor, "amazon"))
        // Older Xen-based instances say "Xen" everywhere except these versions.
        || has(&dmi.product_version, "amazon")
        || has(&dmi.bios_version, "amazon")
    {
        return Some(CloudProvider::Aws);
    }
    if dmi.sys_vendor.trim() == "Google"
        || dmi.product_name.trim() == "Google Compute Engine"
        || dmi.bios_vendor.trim() == "Google"
    {
        return Some(CloudProvider::Gcp);
    }
    if dmi.chassis_asset_tag.trim() == AZURE_ASSET_TAG {
        return Some(CloudProvider::Azure);
    }
    if OTHER_CLOUD_VENDORS.iter().any(|v| has(&dmi.sys_vendor, &v.to_ascii_lowercase()))
        || dmi.chassis_asset_tag.trim() == "OracleCloud.com"
    {
        return Some(CloudProvider::Other);
    }
    None
}

/// The cloud for these DMI strings. On AWS, asks the metadata service for the
/// instance type, spending at most one second and never past `deadline`.
pub(crate) fn detect(dmi: &Dmi, deadline: Instant) -> Option<Cloud> {
    let provider = classify(dmi)?;
    let charges_egress = matches!(provider, CloudProvider::Aws | CloudProvider::Gcp | CloudProvider::Azure);
    let instance_type = match provider {
        CloudProvider::Aws => {
            let deadline = deadline.min(Instant::now() + Duration::from_secs(1));
            // Nitro instances also put the type in product_name, which still
            // works when the metadata service is turned off.
            aws_instance_type(deadline)
                .or_else(|| Some(dmi.product_name.trim().to_string()).filter(|s| is_instance_type(s)))
        }
        _ => None,
    };
    Some(Cloud { provider, instance_type, charges_egress })
}

/// Names like "p5.48xlarge" or "r8i.12xlarge"; refuses anything else so a
/// stray string never reaches the profile.
pub(crate) fn is_instance_type(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.contains('.')
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
}

/// IMDSv2: a PUT for a session token, then a GET with it.
fn aws_instance_type(deadline: Instant) -> Option<String> {
    let (status, token) =
        imds_request("PUT", "/latest/api/token", &[("X-aws-ec2-metadata-token-ttl-seconds", "60")], deadline)?;
    if status != 200 || token.trim().is_empty() {
        return None;
    }
    let (status, body) = imds_request(
        "GET",
        "/latest/meta-data/instance-type",
        &[("X-aws-ec2-metadata-token", token.trim())],
        deadline,
    )?;
    let instance_type = body.trim();
    (status == 200 && is_instance_type(instance_type)).then(|| instance_type.to_string())
}

/// One plain-HTTP request to the link-local metadata address. Hand-written
/// because it is two tiny requests and a client library would be most of
/// this crate's dependency tree.
fn imds_request(method: &str, path: &str, headers: &[(&str, &str)], deadline: Instant) -> Option<(u16, String)> {
    let addr = SocketAddr::from(([169, 254, 169, 254], 80));
    let timeout = Some(remaining(deadline)).filter(|d| !d.is_zero())?;
    let mut stream = TcpStream::connect_timeout(&addr, timeout).ok()?;
    let mut request = format!("{method} {path} HTTP/1.1\r\nHost: 169.254.169.254\r\nConnection: close\r\n");
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    if method == "PUT" {
        request.push_str("Content-Length: 0\r\n");
    }
    request.push_str("\r\n");
    stream.set_write_timeout(Some(remaining(deadline)).filter(|d| !d.is_zero())).ok()?;
    stream.write_all(request.as_bytes()).ok()?;

    let mut response = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        stream.set_read_timeout(Some(remaining(deadline)).filter(|d| !d.is_zero())).ok()?;
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => response.extend_from_slice(&chunk[..n]),
            Err(_) => return None,
        }
        if response.len() > 64 * 1024 || Instant::now() >= deadline {
            return None;
        }
    }
    parse_http_response(&response)
}

/// The status and body of a whole HTTP/1.1 response read until the server
/// closed the connection.
pub(crate) fn parse_http_response(raw: &[u8]) -> Option<(u16, String)> {
    let head_end = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&raw[..head_end]).ok()?;
    let body = &raw[head_end + 4..];
    let mut lines = head.split("\r\n");
    let status: u16 = lines.next()?.split_whitespace().nth(1)?.parse().ok()?;
    let mut chunked = false;
    let mut length = None;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else { continue };
        let value = value.trim();
        if name.eq_ignore_ascii_case("transfer-encoding") && value.eq_ignore_ascii_case("chunked") {
            chunked = true;
        } else if name.eq_ignore_ascii_case("content-length") {
            length = value.parse::<usize>().ok();
        }
    }
    let body = if chunked {
        decode_chunked(body)?
    } else {
        match length {
            Some(n) => body.get(..n)?.to_vec(),
            None => body.to_vec(),
        }
    };
    Some((status, String::from_utf8_lossy(&body).into_owned()))
}

fn decode_chunked(mut rest: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let line_end = rest.windows(2).position(|w| w == b"\r\n")?;
        let size_line = std::str::from_utf8(&rest[..line_end]).ok()?;
        let size = usize::from_str_radix(size_line.split(';').next()?.trim(), 16).ok()?;
        rest = &rest[line_end + 2..];
        if size == 0 {
            return Some(out);
        }
        out.extend_from_slice(rest.get(..size)?);
        rest = rest.get(size + 2..)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dmi(sys_vendor: &str, product_name: &str) -> Dmi {
        Dmi { sys_vendor: sys_vendor.into(), product_name: product_name.into(), ..Dmi::default() }
    }

    #[test]
    fn aws_nitro() {
        let d = Dmi { board_asset_tag: "i-0123456789abcdef0".into(), ..dmi("Amazon EC2", "p5.48xlarge") };
        assert_eq!(classify(&d), Some(CloudProvider::Aws));
    }

    #[test]
    fn aws_old_xen() {
        let d =
            Dmi { product_version: "4.11.amazon".into(), bios_version: "4.11.amazon".into(), ..dmi("Xen", "HVM domU") };
        assert_eq!(classify(&d), Some(CloudProvider::Aws));
    }

    #[test]
    fn gcp() {
        let d = Dmi { bios_vendor: "Google".into(), ..dmi("Google", "Google Compute Engine") };
        assert_eq!(classify(&d), Some(CloudProvider::Gcp));
    }

    #[test]
    fn azure_needs_its_asset_tag() {
        let hyper_v = dmi("Microsoft Corporation", "Virtual Machine");
        assert_eq!(classify(&hyper_v), None);
        let azure = Dmi { chassis_asset_tag: AZURE_ASSET_TAG.into(), ..hyper_v };
        assert_eq!(classify(&azure), Some(CloudProvider::Azure));
    }

    #[test]
    fn smaller_clouds_and_plain_hardware() {
        assert_eq!(classify(&dmi("DigitalOcean", "Droplet")), Some(CloudProvider::Other));
        assert_eq!(classify(&dmi("Hetzner", "vServer")), Some(CloudProvider::Other));
        assert_eq!(classify(&dmi("Dell Inc.", "PowerEdge R760")), None);
        assert_eq!(classify(&dmi("Apple Inc.", "Mac14,14")), None);
        assert_eq!(classify(&Dmi::default()), None);
    }

    #[test]
    fn instance_type_names() {
        assert!(is_instance_type("p5.48xlarge"));
        assert!(is_instance_type("r8i.12xlarge"));
        assert!(is_instance_type("mac2-m2pro.metal"));
        assert!(!is_instance_type("HVM domU"));
        assert!(!is_instance_type("Virtual Machine"));
        assert!(!is_instance_type(""));
        assert!(!is_instance_type("<html>"));
    }

    #[test]
    fn http_response_with_length() {
        let raw = b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 11\r\n\r\np5.48xlarge";
        assert_eq!(parse_http_response(raw), Some((200, "p5.48xlarge".to_string())));
    }

    #[test]
    fn http_response_chunked() {
        let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\np5.4\r\n7\r\n8xlarge\r\n0\r\n\r\n";
        assert_eq!(parse_http_response(raw), Some((200, "p5.48xlarge".to_string())));
    }

    #[test]
    fn http_response_refused_token() {
        let raw = b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        assert_eq!(parse_http_response(raw), Some((401, String::new())));
        assert_eq!(parse_http_response(b"HTTP/1.1 200"), None);
        assert_eq!(parse_http_response(b"garbage\r\n\r\n"), None);
    }

    #[test]
    fn detect_off_aws_asks_nothing() {
        let cloud = detect(&dmi("Google", "Google Compute Engine"), Instant::now()).unwrap();
        assert_eq!(cloud, Cloud { provider: CloudProvider::Gcp, instance_type: None, charges_egress: true });
        let other = detect(&dmi("Hetzner", "vServer"), Instant::now()).unwrap();
        assert!(!other.charges_egress);
        assert_eq!(detect(&dmi("Dell Inc.", "PowerEdge R760"), Instant::now()), None);
    }

    #[test]
    fn detect_on_aws_with_no_time_left_falls_back_to_dmi() {
        // A passed deadline means no network call is made.
        let cloud = detect(&dmi("Amazon EC2", "g6e.xlarge"), Instant::now()).unwrap();
        assert_eq!(cloud.provider, CloudProvider::Aws);
        assert_eq!(cloud.instance_type.as_deref(), Some("g6e.xlarge"));
        assert!(cloud.charges_egress);
    }
}
