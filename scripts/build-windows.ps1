# Build Windows (MSVC, release, LTO): neun-vault.exe tunggal + zip portabel + installer Inno Setup.
# Prasyarat: Rust (target x86_64-pc-windows-msvc), Visual Studio Build Tools; Inno Setup 6 untuk installer.
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")
$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"(.+)"' | Select-Object -First 1).Matches.Groups[1].Value
$dist = "dist"; New-Item -ItemType Directory -Force $dist | Out-Null

Write-Host ">> Build release (MSVC)"
rustup target add x86_64-pc-windows-msvc | Out-Null
cargo build --release --target x86_64-pc-windows-msvc
$exe = "target\x86_64-pc-windows-msvc\release\neun-vault.exe"
Copy-Item $exe "$dist\neun-vault-$version-windows-x64.exe" -Force

Write-Host ">> Zip portabel"
$stage = Join-Path $env:TEMP "neun-portable"
Remove-Item $stage -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory "$stage\NEUN Vault\NeunVaultData" -Force | Out-Null
Copy-Item $exe "$stage\NEUN Vault\neun-vault.exe"
Set-Content "$stage\NEUN Vault\NeunVaultData\BACA-SAYA.txt" "Folder ini membuat NEUN Vault berjalan dalam mode portabel: setelan, ID perangkat, dan file sementara disimpan di sini, bukan di profil Windows. Hapus folder ini untuk kembali ke mode biasa. Folder BRANKAS dipilih terpisah di dalam aplikasi."
Compress-Archive -Path "$stage\NEUN Vault" -DestinationPath "$dist\neun-vault-$version-windows-x64-portable.zip" -Force

Write-Host ">> Installer (Inno Setup)"
$iscc = (Get-Command iscc -ErrorAction SilentlyContinue).Source
if (-not $iscc) { $iscc = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" }
if (Test-Path $iscc) {
  & $iscc "/DAppVersion=$version" "/DSourceExe=..\..\$exe" packaging\windows\neun-vault.iss
} else {
  Write-Warning "Inno Setup tidak ditemukan; installer dilewati. Pasang dari https://jrsoftware.org/isinfo.php"
}
Get-ChildItem $dist
