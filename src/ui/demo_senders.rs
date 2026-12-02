//! Local sender picture fixtures for the mockups demo.
use crate::bimi::{Net, Temporary};
use std::io::{BufRead, BufReader, Cursor, Read, Write};
use std::net::TcpListener;
use std::time::{Duration, Instant};

pub const SERVER: &str = "mail.example.com";
pub const BRAND: &str = "brand.example.test";
pub const GRAVATAR: &str = "delia.marsh@example.org";

pub fn photo_uri() -> Option<String> {
    use base64::Engine;
    let png = png(include_bytes!("../../docs/mockups/assets/sender-contact.svg"))?;
    Some(format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png)))
}

fn png(svg: &[u8]) -> Option<Vec<u8>> {
    let image = crate::avatars::svg_raster(svg)?;
    let mut buf = Cursor::new(Vec::new());
    image.write_to(&mut buf, image::ImageFormat::Png).ok()?;
    Some(buf.into_inner())
}

pub struct Bimi;

impl Net for Bimi {
    fn txt(&self, name: &str) -> Result<Vec<String>, Temporary> {
        let record = match name {
            "_dmarc.brand.example.test" => "v=DMARC1; p=reject",
            "default._bimi.brand.example.test" => "v=BIMI1; a=https://brand.example.test/mark.pem",
            _ => return Ok(vec![]),
        };
        Ok(vec![record.into()])
    }

    fn get(&self, url: &str, max: usize, _: bool) -> Result<Option<Vec<u8>>, Temporary> {
        let pem = concat!(include_str!("../bimi_fixtures/leaf.pem"), "\n", include_str!("../bimi_fixtures/inter.pem"));
        Ok((url == "https://brand.example.test/mark.pem" && pem.len() <= max).then(|| pem.as_bytes().to_vec()))
    }
}

/// A one-request Gravatar stub. The real avatar HTTP client must send the expected hash
/// and query to receive a picture; there is no outbound URL anywhere in the demo.
pub fn serve_gravatar(hash: &str) -> Option<String> {
    if hash != crate::avatars::gravatar_hash(GRAVATAR) { return None; }
    let image = png(include_bytes!("../../docs/mockups/assets/sender-gravatar.svg"))?;
    let listener = TcpListener::bind("127.0.0.1:0").ok()?;
    let addr = listener.local_addr().ok()?;
    listener.set_nonblocking(true).ok()?;
    let path = format!("/avatar/{hash}?s=128&d=404");
    let url = format!("http://{addr}{path}");
    std::thread::Builder::new().name("demo-gravatar".into()).spawn(move || {
        let until = Instant::now() + Duration::from_secs(2);
        while Instant::now() < until {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let timeout = Some(Duration::from_secs(1));
                    let _ = stream.set_read_timeout(timeout);
                    let _ = stream.set_write_timeout(timeout);
                    let mut request = Vec::new();
                    let _ = BufReader::new(&mut stream).take(1024).read_until(b'\n', &mut request);
                    if request.starts_with(format!("GET {path} ").as_bytes()) {
                        let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", image.len());
                        let _ = stream.write_all(&image);
                    } else {
                        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    }
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(5)),
                Err(_) => break,
            }
        }
    }).ok()?;
    Some(url)
}
