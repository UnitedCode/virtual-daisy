use std::{
    env, fs,
    path::{Path, PathBuf},
};

pub fn read(name: impl AsRef<Path>) -> Vec<u8> {
    let directory = env::var_os("VIRTUAL_DAISY_REFERENCE")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/reference"));
    let path = directory.join(name);
    fs::read(&path).unwrap_or_else(|error| panic!("reading {}: {error}", path.display()))
}
