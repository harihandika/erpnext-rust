# Membuat database uji PostgreSQL untuk erpnext-rust, lalu menyimpan URL-nya di variabel pengguna
# FRAPPE_TEST_PG_URL. Tes (`cargo test --workspace`) otomatis memakai database ini bila variabel itu ada.
#
# Jalankan sendiri di terminal. psql akan meminta password superuser PostgreSQL.
# Password role uji dibuat acak oleh skrip ini dan tidak ditampilkan.
# Menjalankan ulang aman: role yang sudah ada diberi password baru.
#
#   powershell -ExecutionPolicy Bypass -File tools\setup_test_pg.ps1

param(
    [string]$Psql = "C:\Program Files\PostgreSQL\18\bin\psql.exe",
    [string]$Superuser = "postgres",
    [string]$Name = "erprust_test",
    [int]$Port = 5432
)
$ErrorActionPreference = "Stop"

$bytes = New-Object byte[] 24
[Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($bytes)
$pass = [Convert]::ToBase64String($bytes) -replace '[^A-Za-z0-9]', 'x'

$sql = @"
DO `$`$ BEGIN
  IF EXISTS (SELECT FROM pg_roles WHERE rolname = '$Name') THEN
    ALTER ROLE $Name LOGIN PASSWORD '$pass';
  ELSE
    CREATE ROLE $Name LOGIN PASSWORD '$pass';
  END IF;
END `$`$;
SELECT 'CREATE DATABASE $Name OWNER $Name' WHERE NOT EXISTS (SELECT FROM pg_database WHERE datname = '$Name')\gexec
"@
$file = [IO.Path]::GetTempFileName()
try {
    Set-Content -Path $file -Value $sql -Encoding ascii
    & $Psql -h localhost -p $Port -U $Superuser -d postgres -v ON_ERROR_STOP=1 -q -f $file
    if ($LASTEXITCODE -ne 0) { throw "psql gagal (exit $LASTEXITCODE)" }
} finally {
    Remove-Item $file -Force -ErrorAction SilentlyContinue
}

[Environment]::SetEnvironmentVariable("FRAPPE_TEST_PG_URL", "postgres://${Name}:$pass@localhost:$Port/$Name", "User")
Write-Host "Selesai: role dan database '$Name' siap, FRAPPE_TEST_PG_URL disimpan untuk pengguna ini."
Write-Host "Buka terminal baru agar variabel itu terbaca."
