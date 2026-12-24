//! A metadata (`.mdo`) project larger than `key_files`, shared by the unit and CLI tests.

use std::collections::BTreeSet;
use std::path::Path;

/// Writes 40 catalogs, the first 20 (`In00`..`In19`) in the `Billing` subsystem, and returns
/// the project-relative paths written.
pub fn write_billing_project(root: &Path) -> BTreeSet<String> {
    let mut written = BTreeSet::new();
    let mut write = |rel: String, text: String| {
        let path = root.join(&rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
        written.insert(rel);
    };
    let mut content = String::new();
    for prefix in ["In", "Out"] {
        for i in 0..20 {
            let name = format!("{prefix}{i:02}");
            write(
                format!("src/Catalogs/{name}/{name}.mdo"),
                format!("<m:Catalog xmlns:m=\"urn:x\"><name>{name}</name></m:Catalog>"),
            );
            write(
                format!("src/Catalogs/{name}/ManagerModule.bsl"),
                "Function Version() Export\n    Return 1;\nEndFunction\n".to_string(),
            );
            if prefix == "In" {
                content.push_str(&format!("<content>Catalog.{name}</content>"));
            }
        }
    }
    write(
        "src/Subsystems/Billing/Billing.mdo".to_string(),
        format!("<m:Subsystem xmlns:m=\"urn:x\"><name>Billing</name>{content}</m:Subsystem>"),
    );
    written
}
