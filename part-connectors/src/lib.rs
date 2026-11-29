//! Works out where every LDraw part connects to others: its studs, the
//! holes studs go into, pins, axles, clips.
//!
//! The LDraw library has the shape of each part and nothing about how parts
//! join. The [LDCad Shadow Library](https://github.com/RolandMelkert/LDCadShadowLibrary)
//! adds that, as a patch over the LDraw library. This crate reads the two
//! together and gives each part a plain list of its connectors.
//!
//! - [`meta`] reads references and shadow lines out of a file's text.
//! - [`snap`] is one connection point, and what a reference does to it.
//! - [`resolve`] gathers the snaps of a file from the files under it.
//! - [`connector`] turns the snaps of a part into its published list.
//!
//! All coordinates are in LDraw space (LDU, -Y up), relative to the part.

pub mod connector;
pub mod meta;
pub mod resolve;
pub mod snap;

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::Path;

use ldraw_parser::Library;

use crate::meta::{scan, Scanned};
use crate::resolve::Files;

/// The LDraw library and the shadow library, on disk.
pub struct Disk {
    pub library: Library,
    /// Every shadow file, read once: there are a few thousand small ones.
    /// By the key of the official file each belongs to.
    pub shadow: HashMap<String, Scanned>,
}

impl Disk {
    /// `library` is the folder that has `parts/` and `p/` of LDraw; `shadow`
    /// the one that has `parts/` and `p/` of the shadow library.
    pub fn open(library: &Path, shadow: &Path) -> io::Result<Disk> {
        let library = Library::open(library)?;
        let mut files = HashMap::new();
        for folder in ["parts", "p"] {
            let dir = shadow.join(folder);
            if dir.is_dir() {
                read_shadow(&dir, folder, &mut files)?;
            }
        }
        if files.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("no shadow files found under {}", shadow.display()),
            ));
        }
        Ok(Disk { library, shadow: files })
    }
}

fn read_shadow(dir: &Path, prefix: &str, files: &mut HashMap<String, Scanned>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().to_lowercase();
        let key = format!("{prefix}/{name}");
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            read_shadow(&entry.path(), &key, files)?;
        } else if file_type.is_file() && name.ends_with(".dat") {
            files.insert(key, scan(&String::from_utf8_lossy(&fs::read(entry.path())?)));
        }
    }
    Ok(())
}

/// Reference names are case-insensitive and may use either slash.
fn normalize(reference: &str) -> String {
    reference.trim().replace('\\', "/").to_lowercase()
}

impl Files for Disk {
    fn locate(&self, reference: &str) -> Option<String> {
        self.library.locate(reference).map(|(key, _)| key)
    }

    fn read(&self, key: &str) -> Option<String> {
        // A key is a reference with the folder it was found in put before it.
        let (_, reference) = key.split_once('/')?;
        let (found, path) = self.library.locate(reference)?;
        if found != key {
            return None;
        }
        // Old files are not always valid UTF-8; what is read here is ASCII either way.
        Some(String::from_utf8_lossy(&fs::read(path).ok()?).into_owned())
    }

    fn shadow(&self, key: &str) -> Option<&Scanned> {
        self.shadow.get(key)
    }

    fn locate_shadow(&self, reference: &str) -> Option<String> {
        let name = normalize(reference);
        ["parts", "p"].iter().map(|folder| format!("{folder}/{name}")).find(|key| self.shadow.contains_key(key))
    }
}

/// `3001.dat` -> `3001`.
pub fn part_id(file_name: &str) -> &str {
    file_name.strip_suffix(".dat").unwrap_or(file_name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connector::connectors;
    use crate::resolve::Resolver;

    /// Writes a small pair of libraries to a folder of its own and opens them.
    fn on_disk(name: &str, official: &[(&str, &str)], shadow: &[(&str, &str)]) -> (Disk, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!("part-connectors-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for (folder, files) in [("ldraw", official), ("shadow", shadow)] {
            for (path, text) in files {
                let path = root.join(folder).join(path);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, text).unwrap();
            }
        }
        (Disk::open(&root.join("ldraw"), &root.join("shadow")).unwrap(), root)
    }

    #[test]
    fn reads_a_brick_from_the_two_libraries_on_disk() {
        let (disk, root) = on_disk(
            "brick",
            &[
                ("p/stud.dat", "0 Stud\n"),
                ("parts/s/3004S01.dat", "0 ~Brick  1 x  2 without Front Face\n"),
                (
                    "parts/3004.dat",
                    "0 Brick  1 x  2\n0 !LDRAW_ORG Part UPDATE 2024-06\n\
                     1 16 0 0 0 1 0 0 0 1 0 0 0 1 s\\3004s01.dat\n\
                     1 16 -10 0 0 1 0 0 0 1 0 0 0 1 stud.dat\n1 16 10 0 0 1 0 0 0 1 0 0 0 1 stud.dat\n",
                ),
            ],
            &[
                ("p/STUD.dat", "0 !LDCAD SNAP_CYL [ID=studC] [gender=M] [caps=one] [secs=R 6 4]\n"),
                ("parts/s/3004s01.dat", "0 !LDCAD SNAP_CYL [gender=F] [caps=one] [secs=S 6 20] [pos=0 24 0] [grid=C 2 1 20 0]\n"),
                ("README.md", "not a shadow file"),
            ],
        );
        assert_eq!(disk.shadow.len(), 2);
        assert_eq!(disk.locate_shadow("S\\3004s01.DAT").as_deref(), Some("parts/s/3004s01.dat"));

        let resolver = Resolver::new(&disk);
        let brick = resolver.file("parts/3004.dat");
        assert_eq!((brick.description.as_str(), brick.update), ("Brick  1 x  2", Some((2024, 6))));
        let written: Vec<String> = connectors(&brick.snaps).iter().map(|c| c.to_json().to_string()).collect();
        assert_eq!(
            written,
            vec![
                r#"{"caps":"A","gender":"M","grid":[2,1,20,0],"kind":"cyl","pos":[-10,0,0],"secs":[["R",6,4]]}"#,
                r#"{"caps":"B","gender":"F","grid":[2,1,20,0],"kind":"cyl","pos":[-10,24,0],"secs":[["S",6,20]]}"#,
            ]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_shadow_folder_with_nothing_in_it_is_an_error() {
        let root = std::env::temp_dir().join(format!("part-connectors-empty-{}", std::process::id()));
        fs::create_dir_all(root.join("ldraw/parts")).unwrap();
        fs::write(root.join("ldraw/parts/a.dat"), "0 A\n").unwrap();
        fs::create_dir_all(root.join("shadow")).unwrap();
        assert!(Disk::open(&root.join("ldraw"), &root.join("shadow")).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn strips_the_extension_from_a_part_file() {
        assert_eq!(part_id("3001.dat"), "3001");
    }
}
