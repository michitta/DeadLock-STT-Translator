//! Only the public issuer goes into Root. Its signing key has no container
//! name, is never serialized, and is released before any certificate is installed.
use super::*;

const ISSUER_PROFILE: [(&CStr, bool, &[u8]); 4] = [
    // CA=true, pathLenConstraint=0; keyCertSign only.
    (c"2.5.29.19", true, b"\x30\x06\x01\x01\xff\x02\x01\x00"),
    (c"2.5.29.15", true, b"\x03\x02\x02\x04"),
    (c"2.5.29.37", false, SERVER_AUTH),
    // permittedSubtrees: DNS localhost. Some verifiers ignore constraints
    // on trust anchors, so the issuer key must never be retained.
    (
        c"2.5.29.30",
        true,
        b"\x30\x0f\xa0\x0d\x30\x0b\x82\x09localhost",
    ),
];

struct SigningKey(NCRYPT_KEY_HANDLE);

impl Drop for SigningKey {
    fn drop(&mut self) {
        if self.0 != 0 {
            unsafe { NCryptFreeObject(self.0) };
        }
    }
}

impl SigningKey {
    fn ephemeral(provider: NCRYPT_PROV_HANDLE) -> Result<Self> {
        let mut key = 0;
        unsafe {
            check(NCryptCreatePersistedKey(
                provider,
                &mut key,
                NCRYPT_RSA_ALGORITHM,
                null(),
                0,
                0,
            ))?;
            let key = Self(key);
            for (property, value) in [
                (NCRYPT_LENGTH_PROPERTY, 2048u32),
                (NCRYPT_EXPORT_POLICY_PROPERTY, 0),
                (NCRYPT_KEY_USAGE_PROPERTY, NCRYPT_ALLOW_SIGNING_FLAG),
            ] {
                check(NCryptSetProperty(
                    key.0,
                    property,
                    value.to_ne_bytes().as_ptr(),
                    4,
                    0,
                ))?;
            }
            check(NCryptFinalizeKey(key.0, 0))?;
            ensure!(
                key_property(key.0, NCRYPT_EXPORT_POLICY_PROPERTY) == Some(0),
                "Ошибка защиты временного ключа."
            );
            Ok(key)
        }
    }

    fn release(mut self) -> Result<()> {
        check(unsafe { NCryptFreeObject(self.0) })?;
        self.0 = 0;
        Ok(())
    }
}

fn issuer_name(id: &str) -> Vec<u8> {
    let name = format!("Deadlock Voice Local TLS {id}");
    let n = name.len() as u8;
    let mut der = vec![
        0x30,
        n + 11,
        0x31,
        n + 9,
        0x30,
        n + 7,
        0x06,
        3,
        0x55,
        4,
        3,
        0x13,
        n,
    ];
    der.extend(name.bytes());
    der
}

pub(super) fn valid_name(name: &CRYPT_INTEGER_BLOB) -> bool {
    let len = name.cbData as usize;
    if len != issuer_name(&"0".repeat(32)).len() || name.pbData.is_null() {
        return false;
    }
    let bytes = unsafe { slice::from_raw_parts(name.pbData, len) };
    let id = &bytes[len - 32..];
    id.iter().all(u8::is_ascii_hexdigit)
        && std::str::from_utf8(id).is_ok_and(|id| issuer_name(id) == bytes)
}

pub(super) fn valid_root(leaf: &CERT_INFO, root: &CERT_INFO) -> bool {
    unsafe {
        ticks(root.NotBefore) == ticks(leaf.NotBefore)
            && ticks(root.NotAfter) == ticks(leaf.NotAfter)
            && valid_name(&root.Subject)
            && CertCompareCertificateName(X509_ASN_ENCODING, &root.Subject, &root.Issuer) != 0
            && CertCompareCertificateName(X509_ASN_ENCODING, &root.Subject, &leaf.Issuer) != 0
            && CertComparePublicKeyInfo(
                X509_ASN_ENCODING,
                &root.SubjectPublicKeyInfo,
                &leaf.SubjectPublicKeyInfo,
            ) == 0
            && root.cExtension as usize == ISSUER_PROFILE.len()
            && matches_profile(
                slice::from_raw_parts(root.rgExtension, ISSUER_PROFILE.len()),
                &ISSUER_PROFILE,
            )
    }
}

pub(super) fn sign(
    provider: NCRYPT_PROV_HANDLE,
    template: &CertContext,
    id: &str,
) -> Result<(CertContext, CertContext)> {
    let key = SigningKey::ephemeral(provider)?;
    let mut name = issuer_name(id);
    let subject = CRYPT_INTEGER_BLOB {
        cbData: name.len() as u32,
        pbData: name.as_mut_ptr(),
    };
    let mut entries = ISSUER_PROFILE.map(extension);
    let exts = CERT_EXTENSIONS {
        cExtension: entries.len() as u32,
        rgExtension: entries.as_mut_ptr(),
    };
    // All pointers in the shallow copy remain owned by template and name until encoding completes.
    let mut info = unsafe { *(*template.as_ptr().cast::<CERT_CONTEXT>()).pCertInfo };
    let start = system_time(ticks(info.NotBefore))?;
    let end = system_time(ticks(info.NotAfter))?;
    info.Issuer = subject;
    let root = unsafe {
        let raw = CertCreateSelfSignCertificate(
            key.0,
            &subject,
            CERT_CREATE_SELFSIGN_NO_KEY_INFO,
            null(),
            &info.SignatureAlgorithm,
            &start,
            &end,
            &exts,
        );
        if raw.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        CertContext::from_ptr(raw.cast())
    };
    let encode = |out, len: &mut u32| -> io::Result<()> {
        if unsafe {
            CryptSignAndEncodeCertificate(
                key.0,
                CERT_NCRYPT_KEY_SPEC,
                X509_ASN_ENCODING,
                X509_CERT_TO_BE_SIGNED,
                (&raw const info).cast(),
                &info.SignatureAlgorithm,
                null(),
                out,
                len,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    };
    let mut len = 0;
    encode(null_mut(), &mut len)?;
    let mut der = vec![0; len as usize];
    encode(der.as_mut_ptr(), &mut len)?;
    key.release()?;
    let leaf = CertContext::new(&der[..len as usize])?;
    let public = CertContext::new(root.to_der())?;
    public.set_friendly_name(&format!("Deadlock Voice Local TLS {id}"))?;
    Ok((leaf, public))
}
