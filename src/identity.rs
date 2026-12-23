use air::{Name, Secret};
use air::names::secp256k1::SecretKey;
use std::{env, fs, io::{self, Write}, os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt}, path::{Path, PathBuf}};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub fn state_dir() -> Result<PathBuf> {
    let dir = env::var_os("ORANGE_BOT_HOME").map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state/orange-bot")))
        .ok_or("set ORANGE_BOT_HOME")?;
    if !dir.exists() {fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;}
    let info = fs::symlink_metadata(&dir)?;
    if !info.is_dir() || info.file_type().is_symlink() {return Err("state path must be a real directory".into());}
    if info.permissions().mode() & 0o077 != 0 {return Err("state directory must be owner-only (mode 700)".into());}
    Ok(dir)
}
fn create_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut f = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    Ok(())
}
pub fn read_private(path: &Path) -> Result<Vec<u8>> {
    let info = fs::symlink_metadata(path)?;
    if !info.is_file() || info.file_type().is_symlink() || info.permissions().mode() & 0o077 != 0 {
        return Err("refusing insecure or non-regular identity file".into());
    }
    Ok(fs::read(path)?)
}
pub fn link_key(dir: &Path) -> Result<()> {
    let path = dir.join("link.secret");
    let key = if path.exists() {serde_json::from_slice::<SecretKey>(&read_private(&path)?)?}
    else {
        let key = SecretKey::new();
        create_private(&path, &serde_json::to_vec(&key)?)?;
        key
    };
    println!("{}", key.public_key());
    Ok(())
}
pub fn import_identity(dir: &Path, sealed: &Path, expected: Name) -> Result<()> {
    if dir.join("identity.secret").exists() {return Err("identity already exists; refusing overwrite".into());}
    let key: SecretKey = serde_json::from_slice(&read_private(&dir.join("link.secret"))?)?;
    let metadata = fs::metadata(sealed)?;
    if !metadata.is_file() || !(65..=8192).contains(&metadata.len()) {return Err("invalid encrypted envelope size".into());}
    let encrypted = fs::read(sealed)?;
    let plaintext = std::panic::catch_unwind(|| key.decrypt(encrypted))
        .map_err(|_| "invalid encrypted envelope")?.map_err(|_| "identity decryption failed")?;
    let secret: Secret = serde_json::from_slice(&plaintext).map_err(|_| "invalid identity envelope")?;
    if secret.name() != expected || !secret.path().is_empty()
        || secret.public(None).public_key().to_string() != expected.to_string()
    {return Err("identity does not match expected root AirName".into());}
    create_private(&dir.join("identity.secret"), &plaintext)?;
    fs::remove_file(dir.join("link.secret"))?;
    println!("Imported public AirName {}", secret.name());
    Ok(())
}
pub fn load(dir: &Path) -> Result<Secret> {
    let s: Secret = serde_json::from_slice(&read_private(&dir.join("identity.secret"))?)
        .map_err(|_| "invalid stored identity")?;
    if !s.path().is_empty() || s.name().to_string()!=s.public(None).public_key().to_string() {
        Err("stored identity must be a root identity".into())
    } else {Ok(s)}
}
pub fn atomic_write(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    let path = dir.join(name);
    let tmp = dir.join(format!(".{}-{}.tmp",name,hex::encode(air::Id::random().as_ref())));
    let mut f = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    fs::rename(tmp,path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identity_envelope_rejects_wrong_airname_and_persists_correct_one() {
        let dir=env::temp_dir().join(format!("orange-bot-identity-test-{}",hex::encode(air::Id::random().as_ref())));
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let key=SecretKey::new();
        create_private(&dir.join("link.secret"),&serde_json::to_vec(&key).unwrap()).unwrap();
        let identity=Secret::new();
        let sealed=dir.join("identity.encrypted");
        create_private(&sealed,&key.public_key().encrypt(serde_json::to_vec(&identity).unwrap())).unwrap();
        assert!(import_identity(&dir,&sealed,Secret::new().name()).is_err());
        assert!(!dir.join("identity.secret").exists());
        assert!(dir.join("link.secret").exists());
        import_identity(&dir,&sealed,identity.name()).unwrap();
        assert_eq!(load(&dir).unwrap().name(),identity.name());
        assert!(!dir.join("link.secret").exists());
        assert_eq!(fs::metadata(dir.join("identity.secret")).unwrap().permissions().mode() & 0o777,0o600);
        fs::remove_dir_all(dir).unwrap();
    }
}
