//! Shared tar input for the layer survey and template staging.

use std::io::Read;
use std::path::Path;

use crate::oci::image::flatten::survey_archive;
use crate::template::store::unpack_template;

/// Run both parsers independently. A rejected layer can be a valid template.
pub fn archive(data: &[u8]) {
    let staging = tempfile::tempdir().expect("temporary template staging");
    let _ = exercise(data, staging.path());
}

fn exercise(data: &[u8], dest: &Path) -> (anyhow::Result<()>, anyhow::Result<()>) {
    let mut tar = data.to_vec();
    let media = if data.starts_with(b"\x1f\x8b") {
        "tar+gzip"
    } else if data.starts_with(b"\x28\xb5\x2f\xfd") {
        "tar+zstd"
    } else {
        // Keep mutations of the first path, type and link target reachable.
        if let Some(block) = tar.get_mut(..512) {
            let mut header = tar::Header::new_old();
            header.as_mut_bytes().copy_from_slice(block);
            header.set_cksum();
            block.copy_from_slice(header.as_bytes());
        }
        "tar"
    };
    let layer = survey_archive(&tar, media);
    let template = if media == "tar+zstd" {
        zstd::Decoder::new(data)
            .map_err(anyhow::Error::from)
            .and_then(|reader| unpack_template(reader.take(2 << 20), dest).map(drop))
    } else {
        unpack_template(tar.as_slice(), dest).map(drop)
    };
    (layer, template)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_reaches_both_parsers_after_path_mutation() {
        let mut tar = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_mode(0o600);
        header.set_size(3);
        tar.append_data(&mut header, "disk.qcow2", &b"abc"[..])
            .unwrap();
        let mut data = tar.into_inner().unwrap();
        let root = tempfile::tempdir().unwrap();
        let dest = root.path().join("stage");
        std::fs::create_dir(&dest).unwrap();
        let (layer, template) = exercise(&data, &dest);
        layer.unwrap();
        template.unwrap();
        assert_eq!(std::fs::read(dest.join("disk.qcow2")).unwrap(), b"abc");

        data[..10].copy_from_slice(b"../outside");
        let (layer, template) = exercise(&data, &dest);
        layer.unwrap();
        let error = template.unwrap_err().to_string();
        assert!(error.contains("unsafe template"));
        assert!(!root.path().join("outside").exists());
        archive(&zstd::encode_all(data.as_slice(), 1).unwrap());
    }
}
