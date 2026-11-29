use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use crate::colors::ColorTable;
use crate::parse::{parse, LdrawFile};

/// Something that can turn a reference name from a type 1 line into a parsed file.
pub trait FileSource {
    fn load(&self, reference: &str) -> Option<Arc<LdrawFile>>;
}

/// An LDraw parts library on disk (the folder that contains `parts/` and `p/`).
pub struct Library {
    /// Normalised relative path (lowercase, forward slashes) -> real path.
    index: HashMap<String, PathBuf>,
    cache: RwLock<HashMap<String, Arc<LdrawFile>>>,
    pub colors: ColorTable,
}

/// Folders searched for a reference, in the order the LDraw standard prescribes.
const SEARCH_ORDER: [&str; 3] = ["parts", "p", "models"];

impl Library {
    pub fn open(root: &Path) -> io::Result<Library> {
        let mut index = HashMap::new();
        for folder in SEARCH_ORDER {
            let dir = root.join(folder);
            if dir.is_dir() {
                scan(&dir, folder, &mut index)?;
            }
        }
        if index.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("no LDraw files found under {}", root.display()),
            ));
        }
        let colors = match fs::read(root.join("LDConfig.ldr")) {
            Ok(bytes) => ColorTable::parse(&String::from_utf8_lossy(&bytes)),
            Err(_) => ColorTable::default(),
        };
        Ok(Library { index, cache: RwLock::new(HashMap::new()), colors })
    }

    /// File names (e.g. `3001.dat`) of every part: the files directly inside `parts/`.
    pub fn part_files(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .index
            .keys()
            .filter_map(|key| key.strip_prefix("parts/"))
            .filter(|name| !name.contains('/') && name.ends_with(".dat"))
            .map(str::to_string)
            .collect();
        names.sort();
        names
    }

    /// Parses a file without keeping it in the cache. Meant for the top-level
    /// parts, which are each needed only once.
    pub fn read_part(&self, file_name: &str) -> io::Result<LdrawFile> {
        let key = format!("parts/{}", normalize(file_name));
        let path = self
            .index
            .get(&key)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, key.clone()))?;
        read_file(path)
    }

    fn find(&self, reference: &str) -> Option<String> {
        let name = normalize(reference);
        SEARCH_ORDER
            .iter()
            .map(|folder| format!("{folder}/{name}"))
            .find(|key| self.index.contains_key(key))
    }

    /// Where a reference leads: the file's place in the library
    /// (`parts/s/3001s01.dat`: lowercase, forward slashes) and on disk. For
    /// tools that want more of a file than its geometry, or that keep
    /// something of their own under the same name.
    pub fn locate(&self, reference: &str) -> Option<(String, &Path)> {
        let key = self.find(reference)?;
        let path = self.index[&key].as_path();
        Some((key, path))
    }
}

impl FileSource for Library {
    fn load(&self, reference: &str) -> Option<Arc<LdrawFile>> {
        let key = self.find(reference)?;
        if let Some(file) = self.cache.read().unwrap().get(&key) {
            return Some(file.clone());
        }
        let file = Arc::new(read_file(&self.index[&key]).ok()?);
        self.cache.write().unwrap().entry(key).or_insert(file.clone());
        Some(file)
    }
}

/// Reference names are case-insensitive and may use either slash.
fn normalize(reference: &str) -> String {
    reference.trim().replace('\\', "/").to_lowercase()
}

fn read_file(path: &Path) -> io::Result<LdrawFile> {
    // Old files are not always valid UTF-8; the geometry is ASCII either way.
    let bytes = fs::read(path)?;
    Ok(parse(&String::from_utf8_lossy(&bytes)))
}

fn scan(dir: &Path, prefix: &str, index: &mut HashMap<String, PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().to_lowercase();
        let key = format!("{prefix}/{name}");
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            scan(&entry.path(), &key, index)?;
        } else if file_type.is_file() && (name.ends_with(".dat") || name.ends_with(".ldr")) {
            index.insert(key, entry.path());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locates_a_reference_in_the_folder_it_is_found_in() {
        let root = std::env::temp_dir().join(format!("ldraw-parser-locate-{}", std::process::id()));
        fs::create_dir_all(root.join("parts/s")).unwrap();
        fs::create_dir_all(root.join("p")).unwrap();
        fs::write(root.join("parts/s/3001S01.dat"), "0 x\n").unwrap();
        fs::write(root.join("p/stud.dat"), "0 x\n").unwrap();
        let library = Library::open(&root).unwrap();

        let (key, path) = library.locate("S\\3001s01.DAT").unwrap();
        assert_eq!(key, "parts/s/3001s01.dat");
        assert!(path.ends_with("parts/s/3001S01.dat"));
        assert_eq!(library.locate("stud.dat").unwrap().0, "p/stud.dat");
        assert!(library.locate("nothing.dat").is_none());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn normalizes_references() {
        assert_eq!(normalize(" S\\3001S01.DAT "), "s/3001s01.dat");
        assert_eq!(normalize("48/1-4cyli.dat"), "48/1-4cyli.dat");
    }
}
