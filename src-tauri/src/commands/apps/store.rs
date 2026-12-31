//! Microsoft Store apps, such as Notepad and Paint. They have no Start menu shortcut
//! file, so Windows is asked for the apps it shows in the Start menu instead.
//!
//! An app whose files cannot be read is left out: people can still add it by name.

use std::path::{Path, PathBuf};

use windows::core::{w, HSTRING, PWSTR};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::Storage::Packaging::Appx::{AppxFactory, IAppxFactory};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, STGM_READ,
};
use windows::Win32::UI::Shell::PropertiesSystem::PSGetPropertyKeyFromName;
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, IShellItem2,
    SHCreateStreamOnFileEx, SHGetKnownFolderItem, KF_FLAG_DEFAULT, SIGDN_NORMALDISPLAY,
};

/// The name people see and the program of each app.
pub(super) fn store_apps() -> Vec<(String, PathBuf)> {
    with_com(|| {
        start_menu_apps().unwrap_or_else(|e| {
            log::warn!("apps: could not list Store apps: {e}");
            Vec::new()
        })
    })
}

fn with_com<T>(work: impl FnOnce() -> T) -> T {
    // SAFETY: undone below, on the same thread, only if it succeeded.
    let started = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
    let result = work();
    if started {
        unsafe { CoUninitialize() };
    }
    result
}

fn start_menu_apps() -> windows::core::Result<Vec<(String, PathBuf)>> {
    let mut apps = Vec::new();
    // SAFETY: COM is started; every pointer outlives its call.
    unsafe {
        let mut folder_key = PROPERTYKEY::default();
        PSGetPropertyKeyFromName(
            w!("System.AppUserModel.PackageInstallPath"),
            &mut folder_key,
        )?;
        let menu: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
        let items: IEnumShellItems = menu.BindToHandler(None, &BHID_EnumItems)?;
        loop {
            let mut next = [None];
            let _ = items.Next(&mut next, None);
            let [Some(item)] = next else {
                return Ok(apps);
            };
            let app = || {
                let item: IShellItem2 = windows::core::Interface::cast(&item).ok()?;
                // Only Store apps have such a folder.
                let folder = text(item.GetString(&folder_key).ok()?)?;
                let id = text(item.GetString(&PKEY_AppUserModel_ID).ok()?)?;
                let name = text(item.GetDisplayName(SIGDN_NORMALDISPLAY).ok()?)?;
                Some((name, program(Path::new(&folder), &id)?))
            };
            apps.extend(app());
        }
    }
}

/// The program that a package starts for one of its apps.
fn program(package: &Path, app_id: &str) -> Option<PathBuf> {
    // SAFETY: COM is started; every pointer outlives its call.
    unsafe {
        let factory: IAppxFactory =
            CoCreateInstance(&AppxFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let manifest = HSTRING::from(package.join("AppxManifest.xml").as_path());
        let manifest = SHCreateStreamOnFileEx(&manifest, STGM_READ.0, 0, false, None).ok()?;
        let apps = factory
            .CreateManifestReader(&manifest)
            .and_then(|reader| reader.GetApplications())
            .ok()?;
        while apps.GetHasCurrent().ok()?.as_bool() {
            let app = apps.GetCurrent().ok()?;
            if text(app.GetAppUserModelId().ok()?).as_deref() == Some(app_id) {
                let program = text(app.GetStringValue(w!("Executable")).ok()?)?;
                return Some(package.join(program));
            }
            let _ = apps.MoveNext().ok()?;
        }
        None
    }
}

/// Takes over a text that Windows allocated.
///
/// # Safety
/// `raw` is null or a text allocated with `CoTaskMemAlloc` that nothing else uses.
unsafe fn text(raw: PWSTR) -> Option<String> {
    if raw.is_null() {
        return None;
    }
    let text = raw.to_string().ok();
    CoTaskMemFree(Some(raw.0.cast()));
    text.filter(|t| !t.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<Package xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10"
  xmlns:uap="http://schemas.microsoft.com/appx/manifest/uap/windows10"
  xmlns:rescap="http://schemas.microsoft.com/appx/manifest/foundation/windows10/restrictedcapabilities">
  <Identity Name="Example.Notes" Publisher="CN=Example" Version="1.0.0.0" ProcessorArchitecture="x64" />
  <Properties><DisplayName>Notes</DisplayName><PublisherDisplayName>Example</PublisherDisplayName><Logo>logo.png</Logo></Properties>
  <Dependencies><TargetDeviceFamily Name="Windows.Desktop" MinVersion="10.0.17763.0" MaxVersionTested="10.0.22621.0" /></Dependencies>
  <Resources><Resource Language="en-us" /></Resources>
  <Applications>
    <Application Id="First" Executable="Other\Other.exe" EntryPoint="Windows.FullTrustApplication">
      <uap:VisualElements DisplayName="Other" Description="Other" BackgroundColor="transparent" Square150x150Logo="a.png" Square44x44Logo="b.png" />
    </Application>
    <Application Id="App" Executable="Notes\Notes.exe" EntryPoint="Windows.FullTrustApplication">
      <uap:VisualElements DisplayName="Notes" Description="Notes" BackgroundColor="transparent" Square150x150Logo="a.png" Square44x44Logo="b.png" />
    </Application>
  </Applications>
  <Capabilities><rescap:Capability Name="runFullTrust" /></Capabilities>
</Package>"#;

    #[test]
    fn finds_the_program_of_the_right_app_in_a_package() {
        let package = std::env::temp_dir().join(format!("blocker-store-{}", std::process::id()));
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(package.join("AppxManifest.xml"), MANIFEST).unwrap();
        with_com(|| {
            // The part after the name is made from the publisher.
            let id = unsafe {
                let factory: IAppxFactory =
                    CoCreateInstance(&AppxFactory, None, CLSCTX_INPROC_SERVER).unwrap();
                let path = HSTRING::from(package.join("AppxManifest.xml").as_path());
                let stream = SHCreateStreamOnFileEx(&path, STGM_READ.0, 0, false, None).unwrap();
                let reader = factory.CreateManifestReader(&stream).unwrap();
                text(
                    reader
                        .GetPackageId()
                        .unwrap()
                        .GetPackageFamilyName()
                        .unwrap(),
                )
                .unwrap()
            };
            assert_eq!(
                program(&package, &format!("{id}!App")),
                Some(package.join(r"Notes\Notes.exe"))
            );
            assert_eq!(program(&package, &format!("{id}!Missing")), None);
        });
        std::fs::remove_dir_all(&package).unwrap();
    }

    #[test]
    fn the_start_menu_can_be_read() {
        // Which apps there are differs from computer to computer.
        with_com(|| start_menu_apps().unwrap());
    }
}
