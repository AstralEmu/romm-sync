//! TLS trust roots for every HTTP client of the workspace.
//!
//! `reqwest` verifies certificates through `rustls-platform-verifier`, which on
//! Android needs a JVM context. A command line process (Termux) has none and
//! panics on the first client, so Android builds load PEM roots from disk.

/// `reqwest` client builder with trust roots that work on the current platform.
pub fn http_client_builder() -> reqwest::ClientBuilder {
    let builder = reqwest::Client::builder();
    #[cfg(target_os = "android")]
    let builder = builder.tls_certs_only(roots::load_from_env());
    builder
}

#[cfg(any(target_os = "android", test))]
mod roots {
    use std::path::{Path, PathBuf};

    use reqwest::Certificate;

    /// Android system trust stores (updatable Conscrypt module first).
    #[cfg(target_os = "android")]
    const SYSTEM_STORES: [&str; 2] = [
        "/apex/com.android.conscrypt/cacerts",
        "/system/etc/security/cacerts",
    ];

    #[cfg(target_os = "android")]
    pub(super) fn load_from_env() -> Vec<Certificate> {
        let explicit = std::env::var_os("SSL_CERT_FILE").map(PathBuf::from);
        let prefix = std::env::var_os("PREFIX").map(PathBuf::from);
        let certs = load(&sources(explicit, prefix.as_deref(), &SYSTEM_STORES));
        if certs.is_empty() {
            tracing::error!("no TLS root certificate found; set SSL_CERT_FILE to a PEM bundle");
        }
        certs
    }

    /// `SSL_CERT_FILE` alone when set, else the Termux bundle then the system stores.
    pub(super) fn sources(
        explicit: Option<PathBuf>,
        prefix: Option<&Path>,
        system: &[&str],
    ) -> Vec<PathBuf> {
        if let Some(file) = explicit.filter(|p| !p.as_os_str().is_empty()) {
            return vec![file];
        }
        prefix
            .map(|p| p.join("etc/tls/cert.pem"))
            .into_iter()
            .chain(system.iter().map(PathBuf::from))
            .collect()
    }

    /// Certificates of the first source (PEM file or directory) that holds any.
    pub(super) fn load(sources: &[PathBuf]) -> Vec<Certificate> {
        sources
            .iter()
            .map(|source| read_source(source))
            .find(|certs| !certs.is_empty())
            .unwrap_or_default()
    }

    fn read_source(source: &Path) -> Vec<Certificate> {
        let files: Vec<PathBuf> = match std::fs::read_dir(source) {
            Ok(entries) => entries.flatten().map(|e| e.path()).collect(),
            Err(_) => vec![source.to_path_buf()],
        };
        files
            .iter()
            .filter_map(|file| std::fs::read(file).ok())
            .filter_map(|pem| Certificate::from_pem_bundle(&pem).ok())
            .flatten()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::roots::{load, sources};
    use std::path::{Path, PathBuf};

    const PEM: &str = "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n";

    #[test]
    fn explicit_file_replaces_every_other_source() {
        let got = sources(Some("/x.pem".into()), Some(Path::new("/p")), &["/s"]);
        assert_eq!(got, vec![PathBuf::from("/x.pem")]);
    }

    #[test]
    fn prefix_bundle_precedes_system_stores() {
        let got = sources(Some("".into()), Some(Path::new("/p")), &["/s"]);
        assert_eq!(
            got,
            vec![PathBuf::from("/p/etc/tls/cert.pem"), PathBuf::from("/s")]
        );
    }

    #[test]
    fn first_source_with_certificates_wins() {
        let dir = std::env::temp_dir().join(format!("romm-tls-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("store")).unwrap();
        std::fs::write(dir.join("store/a.0"), format!("{PEM}text")).unwrap();
        std::fs::write(dir.join("store/b.0"), PEM).unwrap();
        std::fs::write(dir.join("one.pem"), PEM).unwrap();
        let missing = dir.join("missing.pem");
        assert_eq!(load(&[missing.clone(), dir.join("store")]).len(), 2);
        assert_eq!(load(&[dir.join("one.pem"), dir.join("store")]).len(), 1);
        assert!(load(&[missing]).is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
