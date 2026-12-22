//! One AppContainer per cloud page. No network capabilities or loopback exemptions.
use std::{
    ffi::OsStr,
    fs, io,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr::{null, null_mut},
};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE_FLAG_INHERIT, LocalFree, SetHandleInformation},
    Security::{
        Authorization::*, FreeSid, Isolation::*, PSID, SECURITY_ATTRIBUTES, SECURITY_CAPABILITIES,
    },
    System::Threading::*,
};

fn wide(value: impl AsRef<OsStr>) -> Vec<u16> {
    value.as_ref().encode_wide().chain([0]).collect()
}

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

pub(super) struct Sandbox {
    name: String,
    sid: PSID,
    directory: tempfile::TempDir,
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        // SAFETY: this profile and SID were created together and belong only to this launch.
        unsafe {
            FreeSid(self.sid);
            if DeleteAppContainerProfile(wide(&self.name).as_ptr()) < 0 {
                log::warn!("Unable to remove the Servo AppContainer profile");
            }
        }
    }
}

impl Sandbox {
    pub(super) fn new() -> io::Result<(Self, Listener)> {
        let name = format!(
            "Workspace.Servo.{:016x}{:016x}",
            getrandom::u64().map_err(io::Error::other)?,
            getrandom::u64().map_err(io::Error::other)?
        );
        let directory = tempfile::tempdir()?;
        let id = wide(&name);
        let mut sid = null_mut();
        // SAFETY: all strings are NUL terminated and Windows initializes sid on success.
        unsafe {
            let hr = CreateAppContainerProfile(
                id.as_ptr(),
                id.as_ptr(),
                id.as_ptr(),
                null(),
                0,
                &mut sid,
            );
            if hr < 0 {
                return Err(io::Error::from_raw_os_error(hr & 0xffff));
            }
            let sandbox = Self {
                name,
                sid,
                directory,
            };
            let mut text = null_mut();
            check(ConvertSidToStringSidW(sid, &mut text))?;
            let len = (0..).take_while(|i| *text.add(*i) != 0).count();
            let sid_text = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
            LocalFree(text.cast());
            use std::os::windows::process::CommandExt;
            let system = std::env::var_os("SystemRoot")
                .ok_or_else(|| io::Error::other("missing system directory"))?;
            let status = std::process::Command::new(Path::new(&system).join("System32/icacls.exe"))
                .arg(sandbox.directory.path())
                .arg("/grant")
                .arg(format!("*{sid_text}:(OI)(CI)(RX)"))
                .creation_flags(CREATE_NO_WINDOW)
                .output()?;
            if !status.status.success() {
                return Err(io::Error::other(
                    "could not grant AppContainer access to Servo",
                ));
            }
            let listener = Listener {
                path: format!(r"\\.\pipe\{}", sandbox.name),
                security: wide(format!(
                    "D:(A;;GA;;;OW)(A;;GRGW;;;{sid_text})S:(ML;;NW;;;LW)"
                )),
            };
            Ok((sandbox, listener))
        }
    }

    pub(super) fn launch(
        &self,
        executable: &Path,
        input: io::PipeReader,
        output: io::PipeWriter,
    ) -> io::Result<Child> {
        // ANGLE needs execute permission, which is unavailable in the profile's LocalState.
        let directory = self.directory.path();
        let filename = "workspace-web.exe";
        for file in [filename, "libEGL.dll", "libGLESv2.dll"] {
            fs::copy(executable.with_file_name(file), directory.join(file))?;
        }
        let exe = directory.join(filename);
        let mut command = wide(format!("{filename} {}", self.name));
        let mut info = STARTUPINFOEXW::default();
        info.StartupInfo.cb = size_of_val(&info) as u32;
        info.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        info.StartupInfo.hStdInput = input.as_raw_handle();
        info.StartupInfo.hStdOutput = output.as_raw_handle();
        let handles = [input.as_raw_handle(), output.as_raw_handle()];
        // Do not pass the desktop process's credentials or proxy settings into the renderer.
        let mut environment = Vec::new();
        for key in ["LOCALAPPDATA", "SystemRoot", "USERPROFILE", "windir"] {
            if let Some(value) = std::env::var_os(key) {
                environment.extend(format!("{key}=").encode_utf16());
                environment.extend(wide(value));
            }
        }
        environment.push(0);
        let caps = SECURITY_CAPABILITIES {
            AppContainerSid: self.sid,
            ..Default::default()
        };
        let mut pi = PROCESS_INFORMATION::default();
        // SAFETY: the pipes, capability SID, handle list and aligned attribute storage stay alive
        // through CreateProcessW. Only the two child pipe ends can be inherited.
        unsafe {
            for h in handles {
                check(SetHandleInformation(
                    h,
                    HANDLE_FLAG_INHERIT,
                    HANDLE_FLAG_INHERIT,
                ))?;
            }
            let mut len = 0;
            InitializeProcThreadAttributeList(null_mut(), 2, 0, &mut len);
            let mut storage = vec![0usize; len.div_ceil(size_of::<usize>())];
            info.lpAttributeList = storage.as_mut_ptr().cast();
            check(InitializeProcThreadAttributeList(
                info.lpAttributeList,
                2,
                0,
                &mut len,
            ))?;
            let result = (|| {
                for (key, ptr, size) in [
                    (
                        PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
                        (&raw const caps).cast(),
                        size_of_val(&caps),
                    ),
                    (
                        PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
                        handles.as_ptr().cast(),
                        size_of_val(&handles),
                    ),
                ] {
                    check(UpdateProcThreadAttribute(
                        info.lpAttributeList,
                        0,
                        key as usize,
                        ptr,
                        size,
                        null_mut(),
                        null(),
                    ))?;
                }
                check(CreateProcessW(
                    wide(exe).as_ptr(),
                    command.as_mut_ptr(),
                    null(),
                    null(),
                    1,
                    CREATE_NO_WINDOW | EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                    environment.as_ptr().cast(),
                    wide(directory).as_ptr(),
                    &info.StartupInfo,
                    &mut pi,
                ))
            })();
            DeleteProcThreadAttributeList(info.lpAttributeList);
            result?;
            CloseHandle(pi.hThread);
            Ok(Child(OwnedHandle::from_raw_handle(pi.hProcess)))
        }
    }
}

pub(super) struct Child(OwnedHandle);

impl Drop for Child {
    fn drop(&mut self) {
        // SAFETY: the process handle is owned until the wait finishes.
        unsafe {
            TerminateProcess(self.0.as_raw_handle(), 0);
            WaitForSingleObject(self.0.as_raw_handle(), 5000);
        }
    }
}

pub(super) struct Listener {
    path: String,
    security: Vec<u16>,
}

enum PipeInstance {
    First,
    Subsequent,
}

impl Listener {
    fn create(&self, instance: PipeInstance) -> io::Result<NamedPipeServer> {
        let mut attrs = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            ..Default::default()
        };
        // SAFETY: CreateNamedPipe copies the descriptor before LocalFree releases it.
        unsafe {
            check(ConvertStringSecurityDescriptorToSecurityDescriptorW(
                self.security.as_ptr(),
                1,
                &mut attrs.lpSecurityDescriptor,
                null_mut(),
            ))?;
            let pipe = ServerOptions::new()
                .first_pipe_instance(matches!(instance, PipeInstance::First))
                .reject_remote_clients(true)
                .create_with_security_attributes_raw(&self.path, (&raw mut attrs).cast());
            LocalFree(attrs.lpSecurityDescriptor);
            pipe
        }
    }

    pub(super) fn bind(self) -> io::Result<Bound> {
        Ok(Bound(self.create(PipeInstance::First)?, self))
    }
}

pub(super) struct Bound(NamedPipeServer, Listener);
impl Bound {
    pub(super) async fn accept(&mut self) -> io::Result<(NamedPipeServer, ())> {
        self.0.connect().await?;
        let next = self.1.create(PipeInstance::Subsequent)?;
        Ok((std::mem::replace(&mut self.0, next), ()))
    }
}
