//! Standard XDG desktop entries: starting petd at login, and finding it in the
//! app menu. The latter also gives the settings window its icon on Wayland.

use std::{fs, io::Cursor, path::PathBuf};

use anyhow::{Context, Result};

use crate::{daemon::sprites::Sprites, paths, pets};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    Login,
    AppMenu,
}

impl Entry {
    fn file(self) -> PathBuf {
        match self {
            Self::Login => paths::config_home().join("autostart/petd.desktop"),
            Self::AppMenu => paths::data_home().join("applications/petd.desktop"),
        }
    }

    pub fn exists(self) -> bool {
        self.file().exists()
    }

    pub fn set(self, enabled: bool) -> Result<()> {
        let file = self.file();
        if !enabled {
            return match fs::remove_file(&file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    Err(e).with_context(|| format!("cannot remove {}", file.display()))
                }
                _ => Ok(()),
            };
        }
        let exe = quote(&paths::sibling_binary("petd")?.to_string_lossy());
        let mut entry = format!(
            "[Desktop Entry]\nType=Application\nName=petd\nComment=Desktop pet\nExec={exe}\n"
        );
        if self == Self::AppMenu {
            let icon = paths::data_home().join("petd/icon.png");
            let mut png = Cursor::new(Vec::new());
            Sprites::load(pets::BUILTIN_ID)?
                .icon(128)
                .write_to(&mut png, image::ImageFormat::Png)?;
            paths::write_atomic(&icon, png.get_ref())?;
            entry += &format!(
                "Icon={}\nCategories=Utility;\nActions=settings;\n\n\
                 [Desktop Action settings]\nName=Settings\nExec={exe} settings\n",
                icon.to_string_lossy().replace('\\', "\\\\")
            );
        }
        paths::write_atomic(&file, entry.as_bytes())
    }
}

/// Quotes a program for `Exec=` per the Desktop Entry spec: escaped inside
/// quotes, and once more because the value itself is a string.
fn quote(program: &str) -> String {
    let escaped: String = program
        .chars()
        .flat_map(|c| match c {
            '"' | '`' | '$' => vec!['\\', '\\', c],
            '\\' => vec!['\\'; 4],
            '%' => vec!['%', '%'],
            _ => vec![c],
        })
        .collect();
    format!("\"{escaped}\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_programs() {
        assert_eq!(quote("/opt/my pets/petd"), "\"/opt/my pets/petd\"");
        assert_eq!(quote("/a$b/100%"), "\"/a\\\\$b/100%%\"");
    }
}
