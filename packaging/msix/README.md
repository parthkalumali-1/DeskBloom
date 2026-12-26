# Building the Microsoft Store package

This folder creates the Store build separately from the existing Inno Setup EXE release.

## Get the package from GitHub Actions (recommended)

1. Open the [DeskBloom repository](https://github.com/parthkalumali-1/DeskBloom).
2. Select the branch to build.
3. Open **Actions**.
4. Choose **Microsoft Store MSIX**.
5. Click **Run workflow**, keep version **0.1.25.0**, and start the run. Pull requests to `main` that touch the app or its packaging also run it.
6. Wait until the run has a green check mark, open that run, scroll to **Artifacts**, and download **DeskBloom-MSIX-x64**.
7. Extract the downloaded ZIP. It contains:
   - `DeskBloom_0.1.25.0_x64.msix` — the direct app package.
   - `DeskBloom_0.1.25.0_x64.msixupload` — a Store-upload ZIP containing that MSIX.
   - `DeskBloom-MSIX-SHA256SUMS.txt` — checksums for both files.

**Upload recommendation:** In Partner Center, open DeskBloom > the draft submission > **Packages**. Upload `.msixupload` (recommended by Microsoft) or the direct `.msix` package. The upload file contains the package but does not include an .appxsym public-symbol file, so Partner Center crash analytics will not have app symbols for this build.

## Verify the downloaded file

In PowerShell, change to the extracted folder and run:

```powershell
Get-FileHash .\DeskBloom_0.1.25.0_x64.msix -Algorithm SHA256
Get-FileHash .\DeskBloom_0.1.25.0_x64.msixupload -Algorithm SHA256
Get-Content .\DeskBloom-MSIX-SHA256SUMS.txt
```

Compare each hash with the matching line in the checksum file.

## Build manually on Windows

Use a Windows machine with the Rust MSVC toolchain, Windows 10/11 SDK (including MakeAppx.exe), and the Inno Setup dependency used by the existing CI build. From the repository root, run:

```powershell
.\packaging\msix\build-msix.ps1 -Version 0.1.25.0 -SkipInstallTest
```

`-SkipInstallTest` builds the programs and the EXE installer without running it. Without that switch the script reuses `installer\ci-build.ps1`, which also installs and uninstalls DeskBloom, so leave it out only on a test machine such as GitHub Actions.

The icons in `Assets` are the supplied exports of the DeskBloom logo. The script copies them unchanged and lists them in `resources.pri`.

## Package identity and signing

The manifest uses the exact reserved Store identity and publisher from Partner Center. The generated package is intentionally unsigned for Store submission. Do not try to install this raw artifact locally, replace its publisher identity, or sign it with a self-signed test certificate for submission. Microsoft signs MSIX packages after they pass Store certification. If you need a separate local sideload build, it must use a test-signing identity and certificate and must not be uploaded as the Store package.

The Store workflow does not publish or modify the normal EXE release workflow on `main`.
