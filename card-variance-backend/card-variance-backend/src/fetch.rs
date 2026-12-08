// Downloading images from links.
//
// Two kinds of link:
//   - catalogue links, from your own SKU list (trusted)
//   - customer links, typed on the public page (not trusted). These are
//     checked so nobody can make the server open addresses inside your own
//     network (like the database or AWS's internal address 169.254.169.254).

use reqwest::{redirect::Policy, Client, Url};
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

// Biggest image we'll download from a link: 15 MB
pub const MAX_IMAGE_BYTES: usize = 15 * 1024 * 1024;

pub fn catalogue_client() -> Client {
    Client::builder()
        .timeout(Duration::from_secs(30))
        .connect_timeout(Duration::from_secs(10))
        .user_agent("CardVariance/1.0")
        .build()
        .expect("Couldn't set up the HTTP client")
}

// Downloads a catalogue image (from the uploaded SKU list).
pub async fn download_catalogue(client: &Client, link: &str) -> Result<Vec<u8>, String> {
    let url = smaller_shopify_image(parse_link(link)?);
    let response = client.get(url).send().await.map_err(describe_error)?;
    read_body(response).await
}

// Downloads an image from a link a customer typed in.
// Each address is checked before connecting, including after redirects.
pub async fn download_public(link: &str) -> Result<Vec<u8>, String> {
    let mut url = parse_link(link)?;

    for _ in 0..4 {
        let host = url.host_str().ok_or("That link has no website address in it.")?.to_string();
        let port = url.port_or_known_default().unwrap_or(443);
        let address = public_address(&host, port).await?;

        // Connect to exactly the address we checked
        let client = Client::builder()
            .timeout(Duration::from_secs(15))
            .connect_timeout(Duration::from_secs(8))
            .redirect(Policy::none())
            .resolve(&host, address)
            .user_agent("CardVariance/1.0")
            .build()
            .map_err(|e| e.to_string())?;

        let response = client.get(url.clone()).send().await.map_err(describe_error)?;

        if response.status().is_redirection() {
            let location = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or("The link redirected somewhere we couldn't follow.")?;
            url = url.join(location).map_err(|_| "The link redirected to an invalid address.")?;
            if url.scheme() != "http" && url.scheme() != "https" {
                return Err("The link redirected to an address that isn't a web page.".to_string());
            }
            continue;
        }
        return read_body(response).await;
    }
    Err("The link redirected too many times.".to_string())
}

// Shopify's image server can send a smaller copy: add width=800 to the link.
// Much faster to download, and plenty of detail for matching.
fn smaller_shopify_image(mut url: Url) -> Url {
    let is_shopify = url.host_str().is_some_and(|h| h == "cdn.shopify.com" || h.ends_with(".myshopify.com"));
    let has_width = url.query_pairs().any(|(k, _)| k == "width");
    if is_shopify && !has_width {
        url.query_pairs_mut().append_pair("width", "800");
    }
    url
}

fn parse_link(link: &str) -> Result<Url, String> {
    let url = Url::parse(link.trim()).map_err(|_| "That isn't a valid link. It should start with http:// or https://".to_string())?;
    if url.scheme() != "http" && url.scheme() != "https" {
        return Err("The link must start with http:// or https://".to_string());
    }
    Ok(url)
}

async fn read_body(mut response: reqwest::Response) -> Result<Vec<u8>, String> {
    let status = response.status();
    if !status.is_success() {
        return Err(format!("The image link returned an error ({status})."));
    }
    if let Some(len) = response.content_length() {
        if len as usize > MAX_IMAGE_BYTES {
            return Err("The image is larger than 15 MB.".to_string());
        }
    }
    // Read in pieces, so a huge download is stopped early
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(describe_error)? {
        body.extend_from_slice(&chunk);
        if body.len() > MAX_IMAGE_BYTES {
            return Err("The image is larger than 15 MB.".to_string());
        }
    }
    Ok(body)
}

fn describe_error(e: reqwest::Error) -> String {
    if e.is_timeout() {
        "The image link took too long to respond.".to_string()
    } else if e.is_connect() {
        "Couldn't connect to the website in that link.".to_string()
    } else {
        format!("Couldn't download the image: {e}")
    }
}

// Looks up the host and makes sure it's on the public internet.
async fn public_address(host: &str, port: u16) -> Result<SocketAddr, String> {
    let host_only = host.trim_start_matches('[').trim_end_matches(']');
    let addresses: Vec<SocketAddr> = tokio::net::lookup_host((host_only, port))
        .await
        .map_err(|_| format!("Couldn't find the website {host}."))?
        .collect();
    let first = *addresses.first().ok_or_else(|| format!("Couldn't find the website {host}."))?;
    if addresses.iter().any(|a| !is_public(a.ip())) {
        return Err("That link points to a private address, so it can't be used.".to_string());
    }
    Ok(first)
}

fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_unspecified()
                || v4.is_multicast()
                || o[0] == 0
                || (o[0] == 100 && (o[1] & 0xc0) == 64) // 100.64.0.0/10
                || (o[0] == 198 && (o[1] & 0xfe) == 18)) // 198.18.0.0/15
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public(IpAddr::V4(v4));
            }
            let first = v6.segments()[0];
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (first & 0xfe00) == 0xfc00  // unique local
                || (first & 0xffc0) == 0xfe80) // link local
        }
    }
}
