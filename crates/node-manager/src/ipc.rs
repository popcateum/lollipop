use anyhow::{bail, Context, Result};
use serde::de::DeserializeOwned;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub trait LocalStream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> LocalStream for T {}
pub type Stream = Box<dyn LocalStream>;

pub async fn write<T: Serialize>(stream: &mut Stream, message: &T) -> Result<()> {
    let bytes = serde_json::to_vec(message)?;
    stream.write_u32(bytes.len().try_into()?).await?;
    stream.write_all(&bytes).await?;
    stream.flush().await?;
    Ok(())
}
pub async fn read<T: DeserializeOwned>(stream: &mut Stream) -> Result<T> {
    let len = stream.read_u32().await? as usize;
    if len > 2 * 1024 * 1024 {
        bail!("로컬 메시지가 너무 큽니다");
    }
    let mut buf = vec![0; len];
    stream.read_exact(&mut buf).await?;
    Ok(serde_json::from_slice(&buf)?)
}

pub fn private_dir(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(path)
        .with_context(|| format!("디렉터리 생성 실패: {}", path.display()))?;
    Ok(())
}

pub fn runtime(root: &Path) -> Result<PathBuf> {
    private_dir(root)?;
    let path = root.canonicalize()?;
    let hash = hex::encode(Sha256::digest(path.as_os_str().as_encoded_bytes()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // Unix socket paths have a small fixed byte limit, including on macOS.
        let uid = unsafe { libc::geteuid() };
        let dir = Path::new("/tmp").join(format!("lollipop-{uid}-{}", &hash[..24]));
        private_dir(&dir)?;
        let info = fs::symlink_metadata(&dir)?;
        if !info.is_dir() || info.uid() != uid || info.mode() & 0o077 != 0 {
            bail!("안전하지 않은 로컬 IPC 디렉터리: {}", dir.display());
        }
        Ok(dir.join("node.sock"))
    }
    #[cfg(windows)]
    {
        Ok(PathBuf::from(format!(
            r"\\.\pipe\lollipop-node-{}",
            &hash[..32]
        )))
    }
}

#[cfg(unix)]
mod native {
    use super::*;
    use tokio::net::{UnixListener, UnixStream};

    pub struct Listener(UnixListener);
    impl Listener {
        pub fn bind(path: &Path) -> Result<Self> {
            // The profile lock is held when a previous instance's socket is removed.
            match fs::remove_file(path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
            Ok(Self(UnixListener::bind(path)?))
        }
        pub async fn accept(&mut self) -> Result<Stream> {
            let (stream, _) = self.0.accept().await?;
            verify(&stream)?;
            Ok(Box::new(stream))
        }
    }
    fn verify(stream: &UnixStream) -> Result<()> {
        if stream.peer_cred()?.uid() != unsafe { libc::geteuid() } {
            bail!("IPC 사용자 불일치");
        }
        Ok(())
    }
    pub async fn connect(path: &Path) -> Result<Stream> {
        let stream = UnixStream::connect(path).await?;
        verify(&stream)?;
        Ok(Box::new(stream))
    }
    pub fn detach(command: &mut tokio::process::Command) {
        // Only async-signal-safe operations between fork and exec.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 {
                    Err(std::io::Error::last_os_error())
                } else {
                    Ok(())
                }
            });
        }
    }
}

#[cfg(windows)]
mod native {
    use super::*;
    use std::os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle},
    };
    use std::{io, mem, ptr};
    use tokio::net::windows::named_pipe::{
        ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
    };
    use windows_sys::Win32::{
        Foundation::{CloseHandle, LocalFree, ERROR_SUCCESS},
        Security::{
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
                GetSecurityInfo, SE_KERNEL_OBJECT,
            },
            EqualSid, GetTokenInformation, TokenUser, OWNER_SECURITY_INFORMATION,
            SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
        },
        System::Threading::{GetCurrentProcess, OpenProcessToken, CREATE_NO_WINDOW},
    };

    // Keep the buffer alive while the callback reads the SID embedded in TOKEN_USER.
    fn with_user_sid<T>(
        read: impl FnOnce(windows_sys::Win32::Security::PSID) -> Result<T>,
    ) -> Result<T> {
        unsafe {
            let mut token = ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return Err(io::Error::last_os_error().into());
            }
            let mut size = 0;
            GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut size);
            let mut buffer = vec![0usize; (size as usize).div_ceil(mem::size_of::<usize>())];
            let ok = GetTokenInformation(
                token,
                TokenUser,
                buffer.as_mut_ptr().cast(),
                size,
                &mut size,
            );
            let error = io::Error::last_os_error();
            CloseHandle(token);
            if ok == 0 {
                return Err(error.into());
            }
            read((*(buffer.as_ptr() as *const TOKEN_USER)).User.Sid)
        }
    }

    fn user_descriptor() -> Result<Vec<u16>> {
        let user = with_user_sid(|sid| unsafe {
            let mut wide = ptr::null_mut();
            if ConvertSidToStringSidW(sid, &mut wide) == 0 {
                return Err(io::Error::last_os_error().into());
            }
            let mut len = 0;
            while *wide.add(len) != 0 {
                len += 1;
            }
            let text = String::from_utf16(std::slice::from_raw_parts(wide, len));
            LocalFree(wide.cast());
            Ok(text?)
        })?;
        // An elevated token can default its object owner to Administrators. Use
        // the actual user SID for both owner and the only allowed principal.
        Ok(format!("O:{user}D:P(A;;GA;;;{user})")
            .encode_utf16()
            .chain(Some(0))
            .collect())
    }

    fn with_user_security<T>(
        operation: impl FnOnce(&SECURITY_ATTRIBUTES) -> Result<T>,
    ) -> Result<T> {
        let sddl = user_descriptor()?;
        let mut descriptor = ptr::null_mut();
        unsafe {
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                1,
                &mut descriptor,
                ptr::null_mut(),
            ) == 0
            {
                return Err(io::Error::last_os_error().into());
            }
            let attrs = SECURITY_ATTRIBUTES {
                nLength: mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor,
                bInheritHandle: 0,
            };
            let result = operation(&attrs);
            LocalFree(descriptor);
            result
        }
    }
    pub fn private_file(path: &Path) -> Result<fs::File> {
        use windows_sys::Win32::{
            Foundation::{GENERIC_WRITE, INVALID_HANDLE_VALUE},
            Storage::FileSystem::{
                CreateFileW, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ,
            },
        };
        let wide: Vec<_> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        with_user_security(|attrs| unsafe {
            let handle = CreateFileW(
                wide.as_ptr(),
                GENERIC_WRITE,
                FILE_SHARE_READ,
                attrs,
                CREATE_NEW,
                FILE_ATTRIBUTE_NORMAL,
                ptr::null_mut(),
            );
            if handle == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error().into());
            }
            Ok(fs::File::from_raw_handle(handle))
        })
    }
    fn create(path: &Path, first: bool) -> Result<NamedPipeServer> {
        with_user_security(|attrs| unsafe {
            Ok(ServerOptions::new()
                .first_pipe_instance(first)
                .reject_remote_clients(true)
                .create_with_security_attributes_raw(path, attrs as *const _ as *mut _)?)
        })
    }
    fn verify_owner(pipe: &NamedPipeClient) -> Result<()> {
        // A pipe squatter must not receive application requests or file names.
        unsafe {
            let mut owner = ptr::null_mut();
            let mut descriptor = ptr::null_mut();
            let rc = GetSecurityInfo(
                pipe.as_raw_handle(),
                SE_KERNEL_OBJECT,
                OWNER_SECURITY_INFORMATION,
                &mut owner,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut descriptor,
            );
            if rc != ERROR_SUCCESS {
                return Err(io::Error::from_raw_os_error(rc as i32).into());
            }
            let result = with_user_sid(|sid| {
                if EqualSid(owner, sid) == 0 {
                    bail!("IPC 사용자 불일치");
                }
                Ok(())
            });
            LocalFree(descriptor);
            result
        }
    }
    pub struct Listener {
        path: PathBuf,
        next: NamedPipeServer,
    }
    impl Listener {
        pub fn bind(path: &Path) -> Result<Self> {
            Ok(Self {
                path: path.to_owned(),
                next: create(path, true)?,
            })
        }
        pub async fn accept(&mut self) -> Result<Stream> {
            self.next.connect().await?;
            let next = create(&self.path, false)?;
            Ok(Box::new(mem::replace(&mut self.next, next)))
        }
    }
    pub async fn connect(path: &Path) -> Result<Stream> {
        // READ_CONTROL is required to authenticate the owner with GetSecurityInfo.
        let pipe = ClientOptions::new().open(path)?;
        verify_owner(&pipe)?;
        Ok(Box::new(pipe))
    }
    pub fn detach(command: &mut tokio::process::Command) {
        // A console owned by the manager is allocated (hidden) when it starts.
        command.creation_flags(CREATE_NO_WINDOW);
    }
}
#[cfg(windows)]
pub use native::private_file;
pub use native::{connect, detach, Listener};
