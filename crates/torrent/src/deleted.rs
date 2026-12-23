//! What rqbit remembers between two starts, put right before it reads it: a
//! file that had come whole and isn't there any more was deleted or moved by
//! someone, here, in the other of VRV and VRV Server, or in Explorer. rqbit
//! would fetch it again.

use std::collections::HashMap;
use std::io::ErrorKind;
use std::ops::Range;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::{Value, json};

/// The disk it was on is there. A bare drive isn't enough: another disk may
/// have its letter now.
fn disk_is_there(folder: &Path) -> bool {
    folder.ancestors().find(|d| d.is_dir()).is_some_and(|d| d.parent().is_some())
}

/// Piece `i` in rqbit's own list of the pieces it has.
fn bit(i: u32) -> (usize, u8) {
    (i as usize / 8, 0x80 >> (i % 8))
}

/// Whether a file had come whole. Its own pieces say so: one that it shares
/// with a file beside it may be missing since that was deleted.
fn whole(pieces: Range<u32>, offset: u64, len: u64, size: u64, have: &[u8]) -> bool {
    let own: Vec<u32> = pieces.clone().filter(|p| u64::from(*p) * size >= offset && (u64::from(*p) + 1) * size <= offset + len).collect();
    let all = if own.is_empty() { pieces.collect() } else { own };
    all.into_iter().all(|p| have.get(bit(p).0).is_some_and(|b| b & bit(p).1 != 0))
}

/// What rqbit's own list, as it was last saved in `dir`, says of a torrent's
/// files: whether each had come whole, by its index. None without one.
pub fn saved(dir: &Path, hash: &str) -> Option<HashMap<usize, bool>> {
    let have = std::fs::read(dir.join(format!("{hash}.bitv"))).ok()?;
    let bytes = std::fs::read(dir.join(format!("{hash}.torrent"))).ok()?;
    let info = librqbit::torrent_from_bytes(&bytes).ok()?.info.data.validate().ok()?;
    let size = u64::from(info.lengths().default_piece_length());
    Some(info.iter_file_details_ext().enumerate().map(|(i, f)| (i, whole(f.pieces.clone(), f.offset, f.details.len, size, &have))).collect())
}

/// The files that the torrents saved in rqbit's folder `dir` have chosen,
/// whether it runs or not. It keeps their paths: none of them, and no folder
/// they're in, can be called something else. Of one that can't be read it's
/// the whole folder.
pub fn held(dir: &Path) -> Vec<PathBuf> {
    let list: Option<Value> = std::fs::read(dir.join("session.json")).ok().and_then(|b| serde_json::from_slice(&b).ok());
    let all = list.as_ref().and_then(|l| l.get("torrents")).and_then(Value::as_object);
    let of = |t: &Value| -> Option<Vec<PathBuf>> {
        let folder = Path::new(t.get("output_folder")?.as_str()?);
        let files = || {
            let only: Option<Vec<usize>> = t.get("only_files").filter(|v| !v.is_null()).map(|v| serde_json::from_value(v.clone())).transpose().ok()?;
            let bytes = std::fs::read(dir.join(format!("{}.torrent", t.get("info_hash")?.as_str()?))).ok()?;
            let info = librqbit::torrent_from_bytes(&bytes).ok()?.info.data.validate().ok()?;
            let chosen = |i: &usize| only.as_ref().is_none_or(|o| o.contains(i));
            Some(info.iter_file_details_ext().enumerate().filter(|(i, f)| chosen(i) && !f.details.attrs().padding).map(|(_, f)| folder.join(f.details.filename.to_pathbuf())).collect())
        };
        Some(files().unwrap_or_else(|| vec![folder.to_path_buf()]))
    };
    all.into_iter().flat_map(|a| a.values()).filter_map(of).flatten().collect()
}

enum Left {
    All,
    Some,
    Nothing,
}

/// Takes the files that were deleted out of one torrent.
fn without_deleted(dir: &Path, t: &mut Value) -> Result<Left> {
    let word = |k: &str| t.get(k).and_then(Value::as_str).map(str::to_string);
    let (Some(hash), Some(folder)) = (word("info_hash"), word("output_folder")) else { return Ok(Left::All) };
    let folder = Path::new(&folder);
    if !disk_is_there(folder) {
        return Ok(Left::All);
    }
    let only: Option<Vec<usize>> = t.get("only_files").filter(|v| !v.is_null()).map(|v| serde_json::from_value(v.clone())).transpose()?;
    let (bytes, bits) = (dir.join(format!("{hash}.torrent")), dir.join(format!("{hash}.bitv")));
    // Without these nobody knows what had come.
    let (Ok(bytes), Ok(mut have)) = (std::fs::read(bytes), std::fs::read(&bits)) else { return Ok(Left::All) };
    let info = librqbit::torrent_from_bytes(&bytes).map_err(|e| anyhow::anyhow!("{e:#}"))?.info.data.validate()?;
    let size = u64::from(info.lengths().default_piece_length());
    let (mut left, mut gone, mut pieces) = (Vec::new(), 0, Vec::new());
    let mut stays = 0;
    for (i, f) in info.iter_file_details_ext().enumerate() {
        if f.details.attrs().padding || only.as_ref().is_some_and(|o| !o.contains(&i)) {
            continue;
        }
        let whole = whole(f.pieces.clone(), f.offset, f.details.len, size, &have);
        let missing = || std::fs::symlink_metadata(folder.join(f.details.filename.to_pathbuf())).is_err_and(|e| e.kind() == ErrorKind::NotFound);
        if f.details.len > 0 && whole && missing() {
            gone += f.details.len;
            pieces.extend(f.pieces.clone());
        } else {
            stays += f.details.len;
            left.push(i);
        }
    }
    if pieces.is_empty() {
        return Ok(Left::All);
    }
    // A text or a picture alone isn't worth keeping it.
    if stays < gone / 50 {
        return Ok(Left::Nothing);
    }
    for p in pieces {
        have[bit(p).0] &= !bit(p).1;
    }
    std::fs::write(bits, have)?;
    t["only_files"] = json!(left);
    Ok(Left::Some)
}

/// `dir`: rqbit's folder. How many torrents it changed.
pub fn forget(dir: &Path) -> Result<usize> {
    let file = dir.join("session.json");
    let Ok(text) = std::fs::read(&file) else { return Ok(0) };
    let mut list: Value = serde_json::from_slice(&text).context("read the list of torrents")?;
    let Some(all) = list.get_mut("torrents").and_then(Value::as_object_mut) else { return Ok(0) };
    let (mut changed, mut gone) = (0, Vec::new());
    for (id, t) in all.iter_mut() {
        // One that can't be read is left to rqbit.
        match without_deleted(dir, t).unwrap_or(Left::All) {
            Left::All => continue,
            Left::Some => {}
            Left::Nothing => gone.push((id.clone(), t.get("info_hash").and_then(Value::as_str).unwrap_or("").to_string())),
        }
        changed += 1;
    }
    if changed == 0 {
        return Ok(0);
    }
    for (id, _) in &gone {
        all.remove(id);
    }
    let new = file.with_extension("json.new");
    std::fs::write(&new, serde_json::to_vec(&list)?)?;
    std::fs::rename(&new, &file)?;
    for (_, hash) in gone.iter().filter(|g| !g.1.is_empty()) {
        for end in ["torrent", "bitv"] {
            let _ = std::fs::remove_file(dir.join(format!("{hash}.{end}")));
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_disk_that_is_away_is_no_deleted_file() {
        let here = std::env::temp_dir().join("vrv-no-such-show").join("Season 1");
        assert!(disk_is_there(&here));
        assert!(!disk_is_there(Path::new(if cfg!(windows) { "Q:\\TV\\Show" } else { "/no-such-disk/TV/Show" })));
    }
}
