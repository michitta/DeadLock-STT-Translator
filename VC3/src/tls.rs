mod issuer;
use anyhow::{Context, Result, ensure};
use schannel::{
    RawPointer,
    cert_context::CertContext,
    cert_store::{CertAdd, CertStore, CertStoreBuilder},
    schannel_cred::{Direction, Protocol, SchannelCred},
    tls_stream,
};
use std::{
    ffi::CStr,
    io::{self, Read, Write},
    net::TcpStream,
    ptr::{null, null_mut},
    slice,
};
use uuid::Uuid;
use windows_sys::{
    Win32::{
        Foundation::{FILETIME, SYSTEMTIME},
        Security::Cryptography::*,
        System::{SystemInformation::GetSystemTimeAsFileTime, Time::FileTimeToSystemTime},
        UI::WindowsAndMessaging::{IDYES, MB_DEFBUTTON2, MB_ICONQUESTION, MB_YESNO, MessageBoxW},
    },
    core::{PCWSTR, w},
};

const PREFIX: &str = "Deadlock Voice Server - localhost - ";
const MINUTE: u64 = 60 * 10_000_000;
const BACKDATE: u64 = 5 * MINUTE;
const LIFETIME: u64 = 90 * 24 * 60 * MINUTE;
const LOCALHOST_NAME: &[u8] = b"\x30\x14\x31\x12\x30\x10\x06\x03\x55\x04\x03\x13\x09localhost";
const DNS_LOCALHOST: &[u8] = b"\x30\x0b\x82\x09localhost";
const NON_CA: &[u8] = b"\x30\x00";
const SIGN_AND_ENCIPHER: &[u8] = b"\x03\x02\x05\xa0";
const SERVER_AUTH: &[u8] = b"\x30\x0a\x06\x08\x2b\x06\x01\x05\x05\x07\x03\x01";
const PROFILE: [(&CStr, bool, &[u8]); 4] = [
    (c"2.5.29.17", false, DNS_LOCALHOST),
    (c"2.5.29.19", true, NON_CA),
    (c"2.5.29.15", true, SIGN_AND_ENCIPHER),
    (c"2.5.29.37", false, SERVER_AUTH),
];

pub struct ServerTls(SchannelCred);

impl ServerTls {
    pub fn setup() -> Result<Self> {
        if let Some(cert) = find()? {
            return Self::credentials(cert);
        }
        let answer = unsafe {
            MessageBoxW(
                null_mut(),
                w!(
                    "Для связи с чатом Deadlock нужен локальный HTTPS.\n\nСоздать сертификат localhost на 90 дней и добавить его издателя в доверенные корневые центры текущего пользователя Windows? Это затрагивает и другие приложения. Ключ издателя будет уничтожен до установки. Ключ сервера останется на компьютере.\n\nWindows может запросить подтверждение. При отказе микрофон останется выключенным."
                ),
                w!("Deadlock Voice — настройка связи"),
                MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
            )
        };
        ensure!(
            answer == IDYES,
            "Настройка HTTPS отменена. Микрофон выключен."
        );
        install().context("Не удалось настроить сертификат localhost")
    }

    fn credentials(cert: CertContext) -> Result<Self> {
        let credentials = SchannelCred::builder()
            .enabled_protocols(&[Protocol::Tls12, Protocol::Tls13])
            .cert(cert)
            .acquire(Direction::Inbound)?;
        Ok(Self(credentials))
    }

    pub fn accept(&self, stream: TcpStream) -> Result<impl Read + Write> {
        Ok(tls_stream::Builder::new().accept(self.0.clone(), stream)?)
    }
}

fn ticks(time: FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}

fn now() -> u64 {
    let mut time = FILETIME::default();
    unsafe { GetSystemTimeAsFileTime(&mut time) };
    ticks(time)
}

fn system_time(timestamp: u64) -> io::Result<SYSTEMTIME> {
    let time = FILETIME {
        dwLowDateTime: timestamp as u32,
        dwHighDateTime: (timestamp >> 32) as u32,
    };
    let mut result = SYSTEMTIME::default();
    if unsafe { FileTimeToSystemTime(&time, &mut result) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(result)
}

fn blob(data: &'static [u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr().cast_mut(),
    }
}

fn extensions() -> [CERT_EXTENSION; PROFILE.len()] {
    PROFILE.map(extension)
}

fn extension((oid, critical, value): (&'static CStr, bool, &'static [u8])) -> CERT_EXTENSION {
    CERT_EXTENSION {
        pszObjId: oid.as_ptr().cast_mut().cast(),
        fCritical: critical.into(),
        Value: blob(value),
    }
}

fn valid_dates(start: u64, end: u64, current: u64) -> bool {
    start <= current && current < end && end - start <= LIFETIME + BACKDATE
}

unsafe fn matches_extensions(entries: &[CERT_EXTENSION]) -> bool {
    unsafe { matches_profile(entries, &PROFILE) }
}

unsafe fn matches_profile(entries: &[CERT_EXTENSION], expected: &[(&CStr, bool, &[u8])]) -> bool {
    entries.len() == expected.len()
        && expected.iter().all(|&(oid, critical, value)| {
            entries.iter().any(|entry| unsafe {
                (entry.fCritical != 0) == critical
                    && entry.Value.cbData as usize == value.len()
                    && CStr::from_ptr(entry.pszObjId.cast()) == oid
                    && slice::from_raw_parts(entry.Value.pbData, value.len()) == value
            })
        })
}

fn profile(cert: &CertContext, current: u64) -> Option<u64> {
    unsafe {
        let info = &*(*cert.as_ptr().cast::<CERT_CONTEXT>()).pCertInfo;
        let end = ticks(info.NotAfter);
        let name = blob(LOCALHOST_NAME);
        if !valid_dates(ticks(info.NotBefore), end, current)
            || info.cExtension as usize != PROFILE.len()
            || CertCompareCertificateName(X509_ASN_ENCODING, &info.Subject, &name) == 0
            || !issuer::valid_name(&info.Issuer)
            || CStr::from_ptr(info.SignatureAlgorithm.pszObjId.cast()) != c"1.2.840.113549.1.1.11"
            || !matches_extensions(slice::from_raw_parts(info.rgExtension, PROFILE.len()))
        {
            return None;
        }
        Some(end)
    }
}

fn trusted(cert: &CertContext, engine: HCERTCHAINENGINE, hostname: PCWSTR) -> bool {
    let mut ssl = HTTPSPolicyCallbackData {
        Anonymous: HTTPSPolicyCallbackData_0 {
            cbSize: size_of::<HTTPSPolicyCallbackData>() as u32,
        },
        dwAuthType: AUTHTYPE_SERVER,
        fdwChecks: 0,
        pwszServerName: hostname.cast_mut(),
    };
    let policy = CERT_CHAIN_POLICY_PARA {
        cbSize: size_of::<CERT_CHAIN_POLICY_PARA>() as u32,
        pvExtraPolicyPara: (&raw mut ssl).cast(),
        ..Default::default()
    };
    let mut status = CERT_CHAIN_POLICY_STATUS {
        cbSize: size_of::<CERT_CHAIN_POLICY_STATUS>() as u32,
        ..Default::default()
    };
    let mut usage = szOID_PKIX_KP_SERVER_AUTH.cast_mut();
    let params = CERT_CHAIN_PARA {
        cbSize: size_of::<CERT_CHAIN_PARA>() as u32,
        RequestedUsage: CERT_USAGE_MATCH {
            dwType: USAGE_MATCH_TYPE_AND,
            Usage: CTL_USAGE {
                cUsageIdentifier: 1,
                rgpszUsageIdentifier: &mut usage,
            },
        },
        ..Default::default()
    };
    let flags = CERT_CHAIN_CACHE_ONLY_URL_RETRIEVAL | CERT_CHAIN_DISABLE_AUTH_ROOT_AUTO_UPDATE;
    let mut chain = null_mut();
    unsafe {
        if CertGetCertificateChain(
            engine,
            cert.as_ptr().cast(),
            null(),
            null_mut(),
            &params,
            flags,
            null(),
            &mut chain,
        ) == 0
        {
            return false;
        }
        let valid = (*chain).TrustStatus.dwErrorStatus == CERT_TRUST_NO_ERROR
            && CertVerifyCertificateChainPolicy(CERT_CHAIN_POLICY_SSL, chain, &policy, &mut status)
                != 0
            && status.dwError == 0
            && (*chain).cChain == 1
            && (**(*chain).rgpChain).cElement == 2
            && {
                let root = (**(**(*chain).rgpChain).rgpElement.add(1)).pCertContext;
                issuer::valid_root(
                    &*(*cert.as_ptr().cast::<CERT_CONTEXT>()).pCertInfo,
                    &*(*root).pCertInfo,
                )
            };
        CertFreeCertificateChain(chain);
        valid
    }
}

fn key_property(key: NCRYPT_KEY_HANDLE, property: PCWSTR) -> Option<u32> {
    let mut value = [0; 4];
    let mut length = 0;
    let status = unsafe { NCryptGetProperty(key, property, value.as_mut_ptr(), 4, &mut length, 0) };
    (status == 0 && length == 4).then(|| u32::from_ne_bytes(value))
}

fn has_private_key(cert: &CertContext) -> bool {
    let flags = CRYPT_ACQUIRE_ONLY_NCRYPT_KEY_FLAG
        | CRYPT_ACQUIRE_SILENT_FLAG
        | CRYPT_ACQUIRE_COMPARE_KEY_FLAG
        | CRYPT_ACQUIRE_NO_HEALING;
    let (mut key, mut spec, mut owned) = (0, 0, 0);
    unsafe {
        if CryptAcquireCertificatePrivateKey(
            cert.as_ptr().cast(),
            flags,
            null(),
            &mut key,
            &mut spec,
            &mut owned,
        ) == 0
        {
            return false;
        }
        let valid = spec == CERT_NCRYPT_KEY_SPEC
            && key_property(key, NCRYPT_EXPORT_POLICY_PROPERTY) == Some(0)
            && key_property(key, NCRYPT_KEY_TYPE_PROPERTY) == Some(0)
            && key_property(key, NCRYPT_LENGTH_PROPERTY) == Some(2048);
        if owned != 0 {
            NCryptFreeObject(key);
        }
        valid
    }
}

fn find() -> Result<Option<CertContext>> {
    let store = CertStoreBuilder::new()
        .read_only()
        .open_current_user("My")?;
    let current = now();
    Ok(store
        .certs()
        .filter_map(|cert| {
            let end = profile(&cert, current)?;
            (cert.friendly_name().ok()?.starts_with(PREFIX)
                && trusted(&cert, null_mut(), w!("localhost"))
                && has_private_key(&cert))
            .then_some((end, cert))
        })
        .max_by_key(|(end, _)| *end)
        .map(|(_, cert)| cert))
}

fn issue(
    storage: NCRYPT_PROV_HANDLE,
    key: NCRYPT_KEY_HANDLE,
    container: &mut [u16],
) -> Result<(CertContext, CertContext)> {
    let current = now();
    let start = system_time(current - BACKDATE)?;
    let end = system_time(current + LIFETIME)?;
    let algorithm = CRYPT_ALGORITHM_IDENTIFIER {
        pszObjId: szOID_RSA_SHA256RSA.cast_mut(),
        ..Default::default()
    };
    let mut entries = extensions();
    let extensions = CERT_EXTENSIONS {
        cExtension: entries.len() as u32,
        rgExtension: entries.as_mut_ptr(),
    };
    let provider = CRYPT_KEY_PROV_INFO {
        pwszContainerName: container.as_mut_ptr(),
        pwszProvName: MS_KEY_STORAGE_PROVIDER.cast_mut(),
        ..Default::default()
    };
    let id = Uuid::new_v4().simple().to_string();
    let (cert, public) = unsafe {
        let context = CertCreateSelfSignCertificate(
            key,
            &blob(LOCALHOST_NAME),
            CERT_CREATE_SELFSIGN_NO_KEY_INFO,
            null(),
            &algorithm,
            &start,
            &end,
            &extensions,
        );
        if context.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        let template = CertContext::from_ptr(context.cast());
        let (cert, public) = issuer::sign(storage, &template, &id)?;
        if CertSetCertificateContextProperty(
            cert.as_ptr().cast(),
            CERT_KEY_PROV_INFO_PROP_ID,
            0,
            (&raw const provider).cast(),
        ) == 0
        {
            return Err(io::Error::last_os_error().into());
        }
        (cert, public)
    };
    cert.set_friendly_name(&format!("{PREFIX}{id}"))?;
    ensure!(
        profile(&cert, current).is_some() && has_private_key(&cert),
        "Ошибка параметров сертификата."
    );
    Ok((cert, public))
}

fn check(status: i32) -> io::Result<()> {
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(status))
    }
}

struct Installation {
    provider: NCRYPT_PROV_HANDLE,
    key: NCRYPT_KEY_HANDLE,
    personal: Option<CertContext>,
    root: Option<CertContext>,
}

impl Installation {
    fn generate(&mut self) -> Result<(CertContext, CertContext)> {
        let mut container: Vec<_> = format!("DeadlockVoice-{}\0", Uuid::new_v4().simple())
            .encode_utf16()
            .collect();
        unsafe {
            let mut key = 0;
            check(NCryptCreatePersistedKey(
                self.provider,
                &mut key,
                NCRYPT_RSA_ALGORITHM,
                container.as_ptr(),
                0,
                0,
            ))?;
            self.key = key;
            check(NCryptSetProperty(
                self.key,
                NCRYPT_LENGTH_PROPERTY,
                2048u32.to_ne_bytes().as_ptr(),
                4,
                0,
            ))?;
            check(NCryptSetProperty(
                self.key,
                NCRYPT_EXPORT_POLICY_PROPERTY,
                0u32.to_ne_bytes().as_ptr(),
                4,
                0,
            ))?;
            check(NCryptFinalizeKey(self.key, 0))?;
        }
        issue(self.provider, self.key, &mut container)
    }

    fn configure(&mut self, personal: &mut CertStore, root: &mut CertStore) -> Result<ServerTls> {
        let (cert, public) = self.generate()?;
        self.personal = Some(personal.add_cert(&cert, CertAdd::New)?);
        self.root = Some(root.add_cert(&public, CertAdd::New)?);
        let stored = find()?
            .filter(|stored| *stored == cert)
            .context("Windows не подтвердила доверие сертификату localhost.")?;
        ServerTls::credentials(stored)
    }

    fn rollback(&mut self) -> bool {
        if self.key == 0 {
            return true;
        }
        let root_removed = self.root.take().is_none_or(|cert| cert.delete().is_ok());
        let personal_removed = self
            .personal
            .take()
            .is_none_or(|cert| cert.delete().is_ok());
        let key = std::mem::take(&mut self.key);
        let key_removed = unsafe { NCryptDeleteKey(key, 0) == 0 };
        if !key_removed {
            unsafe { NCryptFreeObject(key) };
        }
        root_removed && personal_removed && key_removed
    }
}

impl Drop for Installation {
    fn drop(&mut self) {
        self.rollback();
        unsafe { NCryptFreeObject(self.provider) };
    }
}

fn install() -> Result<ServerTls> {
    let mut personal = CertStore::open_current_user("My")?;
    let mut root = CertStore::open_current_user("Root")?;
    let mut provider = 0;
    check(unsafe { NCryptOpenStorageProvider(&mut provider, MS_KEY_STORAGE_PROVIDER, 0) })?;
    let mut pending = Installation {
        provider,
        key: 0,
        personal: None,
        root: None,
    };
    match pending.configure(&mut personal, &mut root) {
        Ok(server) => {
            unsafe { NCryptFreeObject(std::mem::take(&mut pending.key)) };
            Ok(server)
        }
        Err(error) if !pending.rollback() => {
            Err(error.context("Windows не удалось полностью отменить установку сертификата."))
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_can_move_to_the_listener_thread() {
        fn assert_send<Channel: Send>() {}
        assert_send::<ServerTls>();
    }

    #[test]
    fn validity_is_bounded_and_excludes_expiration() {
        let current = LIFETIME;
        let start = current - BACKDATE;
        let end = current + LIFETIME;
        assert!(valid_dates(start, end, current));
        assert!(valid_dates(start, end, start));
        assert!(!valid_dates(start, end, start - 1));
        assert!(!valid_dates(start, end, end));
        assert!(!valid_dates(start, end + 1, current));
        assert!(!valid_dates(end, start, current));
    }

    #[test]
    fn extensions_are_unique_and_order_independent() {
        let mut entries = extensions();
        entries.reverse();
        assert!(unsafe { matches_extensions(&entries) });
        assert!(!unsafe { matches_extensions(&entries[..3]) });
        entries[0] = entries[1];
        assert!(!unsafe { matches_extensions(&entries) });
    }

    #[test]
    fn rejects_other_names_ca_rights_and_client_auth() {
        for (index, replacement) in [
            (0, b"\x30\x0b\x82\x09otherhost".as_slice()),
            (1, b"\x30\x03\x01\x01\xff"),
            (2, b"\x03\x02\x02\xa4"),
            (3, b"\x30\x0a\x06\x08\x2b\x06\x01\x05\x05\x07\x03\x02"),
        ] {
            let mut entries = extensions();
            entries[index].Value = blob(replacement);
            assert!(!unsafe { matches_extensions(&entries) });
        }
        let mut entries = extensions();
        entries[1].fCritical = 0;
        assert!(!unsafe { matches_extensions(&entries) });
    }

    #[test]
    fn isolated_issuer_and_loopback_tls() -> Result<()> {
        use schannel::cert_store::Memory;
        use std::{net::TcpListener, time::Duration};
        let mut provider = 0;
        check(unsafe { NCryptOpenStorageProvider(&mut provider, MS_KEY_STORAGE_PROVIDER, 0) })?;
        let mut pending = Installation {
            provider,
            key: 0,
            personal: None,
            root: None,
        };
        {
            let (cert, public) = pending.generate().context("generate")?;
            assert!(has_private_key(&cert));
            assert!(!has_private_key(&public));
            assert!(profile(&public, now()).is_none());
            assert!(!trusted(&cert, null_mut(), w!("localhost")));
            let mut store = Memory::new()?.into_store();
            store.add_cert(&public, CertAdd::New)?;
            let config = CERT_CHAIN_ENGINE_CONFIG {
                cbSize: size_of::<CERT_CHAIN_ENGINE_CONFIG>() as u32,
                hExclusiveRoot: unsafe { store.as_ptr().cast() },
                ..Default::default()
            };
            let mut engine = null_mut();
            if unsafe { CertCreateCertificateChainEngine(&config, &mut engine) } == 0 {
                return Err(io::Error::last_os_error().into());
            }
            let valid = trusted(&cert, engine, w!("localhost"));
            let wrong_host = trusted(&cert, engine, w!("example.invalid"));
            unsafe { CertFreeCertificateChainEngine(engine) };
            assert!(valid, "Windows must accept the two-certificate chain");
            assert!(!wrong_host);
            let tls = ServerTls::credentials(cert)?;
            let listener = TcpListener::bind(("127.0.0.1", 0))?;
            let client = TcpStream::connect(listener.local_addr()?)?;
            let (server, _) = listener.accept()?;
            for stream in [&client, &server] {
                stream.set_read_timeout(Some(Duration::from_secs(5)))?;
                stream.set_write_timeout(Some(Duration::from_secs(5)))?;
            }
            let worker = std::thread::spawn(move || -> Result<()> {
                let mut stream = tls.accept(server)?;
                stream.write_all(b"ok")?;
                let mut ack = [0];
                stream.read_exact(&mut ack)?;
                assert_eq!(ack, [1]);
                Ok(())
            });
            let creds = SchannelCred::builder().acquire(Direction::Outbound)?;
            let mut stream = tls_stream::Builder::new()
                .domain("localhost")
                .cert_store(store)
                .connect(creds, client)?;
            let mut buf = [0; 2];
            stream.read_exact(&mut buf)?;
            assert_eq!(&buf, b"ok");
            stream.write_all(&[1])?;
            worker.join().unwrap()?;
        }
        assert!(pending.rollback());
        Ok(())
    }
}
