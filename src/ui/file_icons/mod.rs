//! Which icon a file or folder gets, from Material Icon Theme's mappings:
//! whole file names first (`Cargo.toml`, `Dockerfile`), then extensions from
//! longest to shortest (`a.spec.ts` tries `spec.ts`, then `ts`), then a
//! default. Folders match on their name. All matching ignores case.

use std::fmt;

mod material;

/// An icon from the bundled set. `Display` gives its file stem: the SVG is
/// `<stem>.svg` in the icon folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Icon {
    name: &'static str,
    /// An open folder's variant of the icon.
    open: bool,
}

impl fmt::Display for Icon {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.open {
            write!(f, "{}-open", self.name)
        } else {
            f.write_str(self.name)
        }
    }
}

/// The icon for a file named `file_name` (a name, not a path).
pub fn file_icon(file_name: &str) -> Icon {
    let name = file_name.to_lowercase();
    let found = lookup(material::FILE_NAMES, &name).or_else(|| {
        // Each dot starts a candidate extension; the first dot gives the longest.
        name.match_indices('.')
            .map(|(ix, _)| &name[ix + 1..])
            .filter(|ext| !ext.is_empty())
            .find_map(|ext| lookup(material::FILE_EXTENSIONS, ext))
    });
    Icon {
        name: found.unwrap_or(material::DEFAULT_FILE),
        open: false,
    }
}

/// The icon for a folder named `folder_name`, open or closed.
pub fn folder_icon(folder_name: &str, open: bool) -> Icon {
    let name = folder_name.to_lowercase();
    Icon {
        name: lookup(material::FOLDER_NAMES, &name).unwrap_or(material::DEFAULT_FOLDER),
        open,
    }
}

fn lookup(table: &[(&str, &'static str)], key: &str) -> Option<&'static str> {
    table
        .binary_search_by(|(candidate, _)| (*candidate).cmp(key))
        .ok()
        .map(|ix| table[ix].1)
}
