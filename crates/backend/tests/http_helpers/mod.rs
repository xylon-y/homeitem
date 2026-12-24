//! Shared helpers for HTTP-level backup tests (not a Cargo test target).

use std::io::Write;

use flate2::{write::GzEncoder, Compression};

/// Build one USTAR header with an independently valid checksum.
pub fn tar_header(name: &str, size: u64) -> [u8; 512] {
    assert!(name.is_ascii() && name.len() <= 100);
    let mut header = [0u8; 512];
    header[0..name.len()].copy_from_slice(name.as_bytes());
    header[100..108].copy_from_slice(b"0000644\0");
    header[108..116].copy_from_slice(b"0000000\0");
    header[116..124].copy_from_slice(b"0000000\0");
    header[124..135].copy_from_slice(format!("{size:011o}").as_bytes());
    header[135] = 0;
    header[136..147].copy_from_slice(format!("{:011o}", 1_700_000_000u64).as_bytes());
    header[147] = 0;
    header[148..156].fill(b' ');
    header[156] = b'0';
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    header[329..337].copy_from_slice(b"0000000\0");
    header[337..345].copy_from_slice(b"0000000\0");
    let sum: usize = header.iter().map(|&b| b as usize).sum();
    header[148..154].copy_from_slice(format!("{sum:06o}").as_bytes());
    header[154] = 0;
    header[155] = b' ';
    header
}

/// Write gzip-compressed tar entries plus the two zero end blocks.
pub fn gzip_tar(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    for (name, data) in entries {
        encoder.write_all(&tar_header(name, data.len() as u64)).unwrap();
        encoder.write_all(data).unwrap();
        let padding = (512 - data.len() % 512) % 512;
        if padding > 0 {
            encoder.write_all(&vec![0u8; padding]).unwrap();
        }
    }
    encoder.write_all(&[0u8; 1024]).unwrap();
    encoder.finish().unwrap()
}

/// Build a multipart/form-data body with an optional `confirm` field.
pub fn multipart(filename: &str, bytes: &[u8], confirm: Option<&str>) -> (String, Vec<u8>) {
    let boundary = format!("----homeitem{}", uuid::Uuid::new_v4());
    let mut body = Vec::new();
    if let Some(value) = confirm {
        write!(
            body,
            "--{boundary}\r\nContent-Disposition: form-data; name=\"confirm\"\r\n\r\n{value}\r\n"
        )
        .unwrap();
    }
    write!(
        body,
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: application/gzip\r\n\r\n"
    )
    .unwrap();
    body.extend_from_slice(bytes);
    write!(body, "\r\n--{boundary}--\r\n").unwrap();
    (boundary, body)
}
