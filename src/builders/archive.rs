//! Universal Archive Builder (`src/builders/archive.rs`)
//!
//! Pure-Rust `.zip` and `.tar.gz`/`.tgz` compression and extraction with zip-slip
//! path-traversal checks.

use anyhow::{bail, Context, Result};
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use std::fs::{self, File};
use std::io;
use std::path::Path;
use walkdir::WalkDir;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

pub fn compress_path(src: &Path, dest: &Path) -> Result<()> {
    if !src.exists() {
        bail!("Archive source '{}' does not exist", src.display());
    }
    if let Some(parent) = dest.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let dest_lower = dest.to_string_lossy().to_ascii_lowercase();
    if dest_lower.ends_with(".zip") {
        compress_zip(src, dest)
    } else if dest_lower.ends_with(".tar.gz") || dest_lower.ends_with(".tgz") {
        compress_tar_gz(src, dest)
    } else {
        bail!(
            "Unsupported archive extension for '{}': expected .zip, .tar.gz, or .tgz",
            dest.display()
        )
    }
}

fn compress_zip(src: &Path, dest: &Path) -> Result<()> {
    let file = File::create(dest)
        .with_context(|| format!("Failed to create zip '{}'", dest.display()))?;
    let mut writer = ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    if src.is_file() {
        let name = src
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file");
        writer.start_file(name, options)?;
        let mut f = File::open(src)?;
        io::copy(&mut f, &mut writer)?;
    } else {
        let base_root = src.parent().unwrap_or(src);
        for entry in WalkDir::new(src) {
            let entry = entry?;
            let path = entry.path();
            let rel = path.strip_prefix(base_root).unwrap_or(path);
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            if rel_str.is_empty() {
                continue;
            }
            if entry.file_type().is_dir() {
                writer.add_directory(format!("{}/", rel_str.trim_end_matches('/')), options)?;
            } else {
                writer.start_file(&rel_str, options)?;
                let mut f = File::open(path)?;
                io::copy(&mut f, &mut writer)?;
            }
        }
    }

    writer.finish()?;
    Ok(())
}

fn compress_tar_gz(src: &Path, dest: &Path) -> Result<()> {
    let file = File::create(dest)
        .with_context(|| format!("Failed to create tar.gz '{}'", dest.display()))?;
    let encoder = GzEncoder::new(file, Compression::default());
    let mut builder = tar::Builder::new(encoder);

    if src.is_file() {
        let name = src
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file");
        builder.append_path_with_name(src, name)?;
    } else {
        let root_name = src
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("archive");
        builder.append_dir_all(root_name, src)?;
    }

    let encoder = builder.into_inner()?;
    encoder.finish()?;
    Ok(())
}

pub fn extract_archive(archive: &Path, dest: &Path) -> Result<Vec<String>> {
    if !archive.is_file() {
        bail!("Archive '{}' does not exist", archive.display());
    }
    fs::create_dir_all(dest)?;

    let name_lower = archive.to_string_lossy().to_ascii_lowercase();
    if name_lower.ends_with(".zip") {
        extract_zip(archive, dest)
    } else if name_lower.ends_with(".tar.gz") || name_lower.ends_with(".tgz") {
        extract_tar_gz(archive, dest)
    } else {
        bail!(
            "Unsupported archive extension for '{}': expected .zip, .tar.gz, or .tgz",
            archive.display()
        )
    }
}

fn extract_zip(archive: &Path, dest: &Path) -> Result<Vec<String>> {
    let file = File::open(archive)?;
    let mut zip = ZipArchive::new(file)?;
    let mut extracted = Vec::new();

    for i in 0..zip.len() {
        let mut item = zip.by_index(i)?;
        let Some(safe_rel) = item.enclosed_name() else {
            bail!("Blocked unsafe zip entry path '{}'", item.name());
        };
        let out_path = dest.join(safe_rel);
        if item.is_dir() {
            fs::create_dir_all(&out_path)?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out_file = File::create(&out_path)?;
            io::copy(&mut item, &mut out_file)?;
            extracted.push(out_path.to_string_lossy().into_owned());
        }
    }
    Ok(extracted)
}

fn extract_tar_gz(archive: &Path, dest: &Path) -> Result<Vec<String>> {
    let file = File::open(archive)?;
    let decoder = GzDecoder::new(file);
    let mut tar_archive = tar::Archive::new(decoder);
    let mut extracted = Vec::new();

    for entry_res in tar_archive.entries()? {
        let mut entry = entry_res?;
        let rel = entry.path()?.into_owned();
        if rel.is_absolute()
            || rel
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            bail!("Blocked unsafe tar entry path '{}'", rel.display());
        }
        let out_path = dest.join(&rel);
        if entry.header().entry_type().is_dir() {
            fs::create_dir_all(&out_path)?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)?;
            }
            entry.unpack(&out_path)?;
            extracted.push(out_path.to_string_lossy().into_owned());
        }
    }
    Ok(extracted)
}
