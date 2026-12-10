mod lock;
mod parser;
mod resolve;
mod types;

pub use parser::{format_manifest, parse_manifest};
pub use resolve::{
    add_dependency_to_manifest, collect_zev_files_recursive, discover_manifest,
    init_project_with_template, new_project, resolve_dependencies,
    resolve_dependencies_with_mode, ProjectTemplate,
};
#[cfg(test)]
pub use resolve::{init_project, validate_package_name};
pub use types::*;
