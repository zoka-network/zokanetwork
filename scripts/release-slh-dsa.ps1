<#
.SYNOPSIS
  La tercera firma de las releases: SLH-DSA-SHA2-128s (FIPS 205), basada solo
  en funciones de hash. Va al lado de la firma híbrida Ed25519 + ML-DSA-65 de
  `zoka release sign`, no en su lugar: si un día cayera la hipótesis de
  retículos de ML-DSA, la lista de sumas sigue firmada por una que depende
  solo de SHA-2.

.DESCRIPTION
  Firma el mismo mensaje que `zoka release sign`: el dominio
  «ZOKA release SHA256SUMS v1», un byte 0x1f y el archivo. El dominio va
  también como context string de SLH-DSA, igual que en ML-DSA. La firma queda
  en <archivo>.slh-dsa.sig (7.856 bytes, binaria) y se verifica con
  OpenSSL 3.5 o más nuevo, sin software de Zoka (docs/release-verification.md).

  La clave vive en %APPDATA%\Zoka\release-slh-dsa (otra carpeta con
  ZOKA_RELEASE_SLH_DSA_DIR):
    release-slh-dsa.key.pem   la clave privada, cifrada (PKCS#8, AES-256)
    key-password.dpapi        la contraseña de ese archivo, cifrada con DPAPI
                              para este usuario de Windows
    release-slh-dsa.pub.pem   la clave pública
  La contraseña se genera al azar al crear la clave; nadie la escribe ni la
  ve. La clave privada nunca queda en claro en el disco: OpenSSL la abre en
  memoria con la contraseña, que le llega por una variable de entorno.

  -Crear      genera la clave (nunca pisa una existente) y muestra su huella.
  -Huella     muestra la huella: SHA-256 de los 32 bytes de la clave pública.
  -ExportarPublica -Salida <archivo .pem>   la clave pública, para publicarla.
  -Firmar <archivo>   escribe <archivo>.slh-dsa.sig (nunca pisa) y la
              verifica en el acto. Se niega si la clave no es la publicada en
              docs/release-slh-dsa.pub.pem.
  -Verificar <archivo> [-Firma <.sig>] [-Publica <.pem>]   con la pública del
              repo si no se da otra.
  -Respaldar -Destino <carpeta> [-ContrasenaNueva <archivo en otra carpeta>]
              copia la clave cifrada con una contraseña propia. Con
              -ContrasenaNueva la genera al azar y la guarda en ese archivo;
              si no, la pide por teclado.
  -Restaurar -Origen <carpeta> [-ContrasenaArchivo <archivo>]   lo inverso,
              en una PC nueva. Sin -ContrasenaArchivo pide la contraseña.

.EXAMPLE
  .\scripts\release-slh-dsa.ps1 -Crear
  .\scripts\release-slh-dsa.ps1 -Respaldar -Destino <carpeta de la copia> -ContrasenaNueva <otra carpeta>\clave-release-slh-dsa-contrasena.txt
  .\scripts\release-slh-dsa.ps1 -Firmar .\SHA256SUMS.txt
  .\scripts\release-slh-dsa.ps1 -Verificar .\SHA256SUMS.txt
#>
[CmdletBinding()]
param(
    [switch]$Crear,
    [switch]$Huella,
    [switch]$ExportarPublica,
    [string]$Firmar,
    [string]$Verificar,
    [switch]$Respaldar,
    [switch]$Restaurar,
    [string]$Firma,
    [string]$Publica,
    [string]$Salida,
    [string]$Destino,
    [string]$Origen,
    [string]$ContrasenaNueva,
    [string]$ContrasenaArchivo
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$Carpeta = if ($env:ZOKA_RELEASE_SLH_DSA_DIR) { $env:ZOKA_RELEASE_SLH_DSA_DIR } else { Join-Path $env:APPDATA 'Zoka\release-slh-dsa' }
$Privada = Join-Path $Carpeta 'release-slh-dsa.key.pem'
$ClaveDpapi = Join-Path $Carpeta 'key-password.dpapi'
$PublicaLocal = Join-Path $Carpeta 'release-slh-dsa.pub.pem'
$Repo = Split-Path -Parent $PSScriptRoot
$PublicaRepo = Join-Path $Repo 'docs\release-slh-dsa.pub.pem'
$Copia = 'release-slh-dsa-respaldo.pem'
$Algoritmo = 'SLH-DSA-SHA2-128s'
$Dominio = 'ZOKA release SHA256SUMS v1'
$VarClave = 'ZOKA_RELEASE_SLH_DSA_PASSWORD'
$VarCopia = 'ZOKA_RELEASE_SLH_DSA_BACKUP_PASSWORD'

# Las carpetas de la copia no tienen valor por omisión: cada uno elige
# dónde guarda la suya, y esa ruta no va en un repositorio público.
if ($Respaldar -and -not $Destino) { throw 'Falta -Destino: la carpeta donde va la copia (fuera de esta PC si se puede).' }
if ($Restaurar -and -not $Origen) { throw 'Falta -Origen: la carpeta donde está la copia.' }

$elegidas = @($Crear, $Huella, $ExportarPublica, [bool]$Firmar, [bool]$Verificar, $Respaldar, $Restaurar) | Where-Object { $_ }
if (@($elegidas).Count -ne 1) {
    throw 'Elegí una sola acción: -Crear, -Huella, -ExportarPublica, -Firmar, -Verificar, -Respaldar o -Restaurar.'
}

# OpenSSL 3.5 o más nuevo: el primero que trae SLH-DSA. Git for Windows lo
# trae; otro con ZOKA_OPENSSL.
function Find-OpenSSL {
    $candidatos = @()
    if ($env:ZOKA_OPENSSL) { $candidatos += $env:ZOKA_OPENSSL }
    $enPath = Get-Command openssl -ErrorAction SilentlyContinue
    if ($enPath) { $candidatos += $enPath.Source }
    $candidatos += 'C:\Program Files\Git\mingw64\bin\openssl.exe'
    foreach ($c in $candidatos) {
        if (-not (Test-Path $c)) { continue }
        $version = (& $c version) 2>$null
        if ($version -match '^OpenSSL (\d+)\.(\d+)') {
            $mayor = [int]$Matches[1]; $menor = [int]$Matches[2]
            if ($mayor -gt 3 -or ($mayor -eq 3 -and $menor -ge 5)) { return $c }
        }
    }
    throw 'Hace falta OpenSSL 3.5 o más nuevo (el de Git for Windows sirve; otro con ZOKA_OPENSSL).'
}
$OpenSSL = Find-OpenSSL

# Un programa de consola, sin que PowerShell 5.1 tome lo que escribe en stderr
# como un error: decide su código de salida.
function Invoke-Programa([string[]]$Argumentos) {
    $antes = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        $salidaPrograma = & $OpenSSL @Argumentos 2>&1 | ForEach-Object { "$_" }
        $codigo = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $antes
    }
    if ($codigo -ne 0) {
        throw "openssl $($Argumentos[0]) terminó con $codigo`n$($salidaPrograma -join "`n")"
    }
    return $salidaPrograma
}

function New-Contrasena {
    $bytes = New-Object byte[] 32
    $azar = [Security.Cryptography.RandomNumberGenerator]::Create()
    $azar.GetBytes($bytes)
    $azar.Dispose()
    return ([Convert]::ToBase64String($bytes) -replace '[+/=]', '')
}

function Save-Contrasena([string]$Texto) {
    ConvertTo-SecureString $Texto -AsPlainText -Force |
        ConvertFrom-SecureString |
        Set-Content -Encoding ascii -Path $ClaveDpapi
}

function ConvertTo-Texto([Security.SecureString]$Segura) {
    $bstr = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($Segura)
    try {
        return [Runtime.InteropServices.Marshal]::PtrToStringBSTR($bstr)
    } finally {
        [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($bstr)
    }
}

function Get-Contrasena {
    if (-not ((Test-Path $Privada) -and (Test-Path $ClaveDpapi))) {
        throw "No hay clave SLH-DSA en $Carpeta. Creala con -Crear o traela con -Restaurar."
    }
    $segura = (Get-Content -Raw $ClaveDpapi).Trim() | ConvertTo-SecureString
    return ConvertTo-Texto $segura
}

# La última línea no vacía de un archivo de contraseña (el de -ContrasenaNueva
# trae dos líneas de explicación arriba).
function Read-ContrasenaArchivo([string]$Archivo) {
    $linea = Get-Content -Encoding utf8 $Archivo | Where-Object { $_.Trim() } | Select-Object -Last 1
    if (-not $linea) { throw "No hay contraseña en $Archivo." }
    return $linea.Trim()
}

# La huella: SHA-256 de la clave pública en crudo (los últimos 32 bytes del
# DER), en grupos de ocho como la de la clave híbrida de releases.
function Get-Huella([string]$Pem) {
    $der = Join-Path ([IO.Path]::GetTempPath()) ("slh-dsa-pub-" + [Guid]::NewGuid().ToString('N') + '.der')
    try {
        Invoke-Programa @('pkey', '-pubin', '-in', $Pem, '-outform', 'DER', '-out', $der) | Out-Null
        $bytes = [IO.File]::ReadAllBytes($der)
    } finally {
        Remove-Item -Force $der -ErrorAction SilentlyContinue
    }
    if ($bytes.Length -lt 32) { throw "$Pem no parece una clave pública SLH-DSA." }
    $crudo = $bytes[($bytes.Length - 32)..($bytes.Length - 1)]
    $sha = [Security.Cryptography.SHA256]::Create()
    $hex = -join ($sha.ComputeHash([byte[]]$crudo) | ForEach-Object { $_.ToString('x2') })
    $sha.Dispose()
    return (($hex -split '(.{8})' | Where-Object { $_ }) -join ' ')
}

# El mensaje que se firma: el dominio, un byte 0x1f y el archivo entero.
function New-Mensaje([string]$Archivo) {
    $dominio = [Text.Encoding]::ASCII.GetBytes($Dominio)
    $contenido = [IO.File]::ReadAllBytes((Resolve-Path $Archivo).Path)
    $mensaje = New-Object byte[] ($dominio.Length + 1 + $contenido.Length)
    [Array]::Copy($dominio, 0, $mensaje, 0, $dominio.Length)
    $mensaje[$dominio.Length] = 0x1f
    [Array]::Copy($contenido, 0, $mensaje, $dominio.Length + 1, $contenido.Length)
    $ruta = Join-Path ([IO.Path]::GetTempPath()) ("slh-dsa-msg-" + [Guid]::NewGuid().ToString('N') + '.bin')
    [IO.File]::WriteAllBytes($ruta, $mensaje)
    return $ruta
}

function Test-Firma([string]$Archivo, [string]$ArchivoFirma, [string]$Pem) {
    $mensaje = New-Mensaje $Archivo
    try {
        $antes = $ErrorActionPreference
        $ErrorActionPreference = 'Continue'
        try {
            $null = & $OpenSSL pkeyutl -verify -pubin -inkey $Pem -rawin -in $mensaje -sigfile $ArchivoFirma `
                -pkeyopt "context-string:$Dominio" 2>&1
            $codigo = $LASTEXITCODE
        } finally {
            $ErrorActionPreference = $antes
        }
        return ($codigo -eq 0)
    } finally {
        Remove-Item -Force $mensaje -ErrorAction SilentlyContinue
    }
}

# La pública que sale de la privada, para compararla con la guardada y con la
# del repo.
function Get-PublicaDeLaPrivada {
    $pem = Join-Path ([IO.Path]::GetTempPath()) ("slh-dsa-pub-" + [Guid]::NewGuid().ToString('N') + '.pem')
    Invoke-Programa @('pkey', '-in', $Privada, '-passin', "env:$VarClave", '-pubout', '-out', $pem) | Out-Null
    return $pem
}

function Clear-Variables {
    foreach ($nombre in @($VarClave, $VarCopia)) {
        Remove-Item "Env:$nombre" -ErrorAction SilentlyContinue
    }
}

try {
    if ($Crear) {
        if ((Test-Path $Privada) -or (Test-Path $ClaveDpapi)) {
            throw "Ya hay una clave SLH-DSA en $Carpeta. No se pisa."
        }
        New-Item -ItemType Directory -Force -Path $Carpeta | Out-Null
        $contrasena = New-Contrasena
        # Primero la contraseña: una clave cifrada sin ella no se abre nunca más.
        Save-Contrasena $contrasena
        Set-Item "Env:$VarClave" $contrasena
        $contrasena = $null
        try {
            Invoke-Programa @('genpkey', '-algorithm', $Algoritmo, '-aes-256-cbc', '-pass', "env:$VarClave",
                '-out', $Privada) | Out-Null
            Invoke-Programa @('pkey', '-in', $Privada, '-passin', "env:$VarClave", '-pubout', '-out', $PublicaLocal) | Out-Null
        } catch {
            Remove-Item -Force $ClaveDpapi, $Privada, $PublicaLocal -ErrorAction SilentlyContinue
            throw
        }
        if ((Get-Contrasena) -cne $env:ZOKA_RELEASE_SLH_DSA_PASSWORD) { throw 'La contraseña guardada no coincide.' }
        Write-Host "Clave $Algoritmo creada en $Carpeta."
        Write-Host "Huella SHA-256: $(Get-Huella $PublicaLocal)"
        Write-Host 'Falta la copia: .\scripts\release-slh-dsa.ps1 -Respaldar -Destino <carpeta>'
    }
    elseif ($Huella) {
        if (-not (Test-Path $PublicaLocal)) { throw "No hay clave SLH-DSA en $Carpeta." }
        Write-Host "Huella SHA-256 de la clave $Algoritmo de releases: $(Get-Huella $PublicaLocal)"
    }
    elseif ($ExportarPublica) {
        if (-not $Salida) { throw 'Falta -Salida, el archivo .pem de la clave pública.' }
        if (Test-Path $Salida) { throw "Ya existe $Salida. No se pisa." }
        if (-not (Test-Path $PublicaLocal)) { throw "No hay clave SLH-DSA en $Carpeta." }
        Copy-Item $PublicaLocal $Salida
        Write-Host "Clave pública: $Salida (huella $(Get-Huella $Salida))"
    }
    elseif ($Firmar) {
        if (-not (Test-Path $Firmar)) { throw "No existe $Firmar." }
        $salidaFirma = "$((Resolve-Path $Firmar).Path).slh-dsa.sig"
        if (Test-Path $salidaFirma) { throw "Ya existe $salidaFirma. No se pisa." }
        Set-Item "Env:$VarClave" (Get-Contrasena)
        $derivada = Get-PublicaDeLaPrivada
        try {
            $huellaClave = Get-Huella $derivada
            if ($huellaClave -ne (Get-Huella $PublicaLocal)) { throw 'La clave privada no corresponde a la pública guardada.' }
            if ((Test-Path $PublicaRepo) -and $huellaClave -ne (Get-Huella $PublicaRepo)) {
                throw "La clave de esta PC no es la publicada en $PublicaRepo. No se firma."
            }
        } finally {
            Remove-Item -Force $derivada -ErrorAction SilentlyContinue
        }
        $mensaje = New-Mensaje $Firmar
        try {
            Invoke-Programa @('pkeyutl', '-sign', '-inkey', $Privada, '-passin', "env:$VarClave", '-rawin',
                '-in', $mensaje, '-out', $salidaFirma, '-pkeyopt', "context-string:$Dominio") | Out-Null
        } finally {
            Remove-Item -Force $mensaje -ErrorAction SilentlyContinue
        }
        if (-not (Test-Firma $Firmar $salidaFirma $PublicaLocal)) {
            Remove-Item -Force $salidaFirma -ErrorAction SilentlyContinue
            throw 'La firma recién hecha no verifica. No se dejó nada.'
        }
        Write-Host "Firma $Algoritmo en $salidaFirma (clave $huellaClave)."
    }
    elseif ($Verificar) {
        if (-not (Test-Path $Verificar)) { throw "No existe $Verificar." }
        $archivoFirma = if ($Firma) { $Firma } else { "$((Resolve-Path $Verificar).Path).slh-dsa.sig" }
        if (-not (Test-Path $archivoFirma)) { throw "No encuentro la firma $archivoFirma." }
        $pem = if ($Publica) { $Publica } elseif (Test-Path $PublicaRepo) { $PublicaRepo } else { $PublicaLocal }
        if (-not (Test-Path $pem)) { throw "No encuentro la clave pública $pem." }
        if (Test-Firma $Verificar $archivoFirma $pem) {
            Write-Host "Firma $Algoritmo válida (clave $(Get-Huella $pem))."
        } else {
            throw "La firma $Algoritmo NO verifica con la clave $(Get-Huella $pem)."
        }
    }
    elseif ($Respaldar) {
        Set-Item "Env:$VarClave" (Get-Contrasena)
        $destinoArchivo = Join-Path $Destino $Copia
        if (Test-Path $destinoArchivo) { throw "Ya hay una copia en $destinoArchivo. No se pisa." }
        if ($ContrasenaNueva) {
            # Al azar, a un archivo aparte; no se muestra.
            if (Test-Path $ContrasenaNueva) { throw "Ya existe $ContrasenaNueva. No se pisa." }
            $carpetaContrasena = Split-Path -Parent ([IO.Path]::GetFullPath($ContrasenaNueva))
            if ($carpetaContrasena -eq [IO.Path]::GetFullPath($Destino).TrimEnd('\')) {
                throw 'La contraseña va en otra carpeta que la copia.'
            }
            New-Item -ItemType Directory -Force -Path $carpetaContrasena | Out-Null
            $nueva = New-Contrasena
            @(
                'Contraseña de la copia de la clave SLH-DSA de las releases de Zoka.',
                "La copia está en $Destino. Pasala a papel y guardala lejos de la copia.",
                $nueva
            ) | Set-Content -Encoding utf8 -Path $ContrasenaNueva
            Set-Item "Env:$VarCopia" $nueva
            $nueva = $null
        } else {
            $primera = ConvertTo-Texto (Read-Host 'Contraseña para la copia (al menos 12 caracteres)' -AsSecureString)
            $segunda = ConvertTo-Texto (Read-Host 'Repetila' -AsSecureString)
            if ($primera -cne $segunda) { throw 'Las dos contraseñas no coinciden. No se hizo nada.' }
            if ($primera.Length -lt 12) { throw 'Tiene menos de 12 caracteres. No se hizo nada.' }
            Set-Item "Env:$VarCopia" $primera
        }
        New-Item -ItemType Directory -Force -Path $Destino | Out-Null
        Invoke-Programa @('pkey', '-in', $Privada, '-passin', "env:$VarClave", '-aes-256-cbc',
            '-passout', "env:$VarCopia", '-out', $destinoArchivo) | Out-Null
        # La copia se abre con su contraseña y da la misma pública.
        $deLaCopia = Join-Path ([IO.Path]::GetTempPath()) ("slh-dsa-pub-" + [Guid]::NewGuid().ToString('N') + '.pem')
        try {
            Invoke-Programa @('pkey', '-in', $destinoArchivo, '-passin', "env:$VarCopia", '-pubout', '-out', $deLaCopia) | Out-Null
            $huellaClave = Get-Huella $PublicaLocal
            if ((Get-Huella $deLaCopia) -ne $huellaClave) { throw 'La copia no da la misma clave pública.' }
        } finally {
            Remove-Item -Force $deLaCopia -ErrorAction SilentlyContinue
        }
        Copy-Item $PublicaLocal (Join-Path $Destino 'release-slh-dsa.pub.pem')
        @(
            'Copia de la clave SLH-DSA-SHA2-128s de las releases de Zoka (cifrada).',
            "Huella SHA-256 de la clave pública: $huellaClave",
            'Se abre con la contraseña guardada aparte al hacerla.',
            'Restaurar en otra PC: .\scripts\release-slh-dsa.ps1 -Restaurar -Origen <esta carpeta>'
        ) | Set-Content -Encoding utf8 -Path (Join-Path $Destino 'LEEME.txt')
        Write-Host "Copia hecha y comprobada en $Destino (clave $huellaClave)."
    }
    elseif ($Restaurar) {
        if ((Test-Path $Privada) -or (Test-Path $ClaveDpapi)) {
            throw "Ya hay una clave SLH-DSA en $Carpeta. No se pisa."
        }
        $origenArchivo = Join-Path $Origen $Copia
        if (-not (Test-Path $origenArchivo)) { throw "No encuentro la copia en $origenArchivo." }
        if ($ContrasenaArchivo) {
            Set-Item "Env:$VarCopia" (Read-ContrasenaArchivo $ContrasenaArchivo)
        } else {
            Set-Item "Env:$VarCopia" (ConvertTo-Texto (Read-Host 'Contraseña de la copia' -AsSecureString))
        }
        New-Item -ItemType Directory -Force -Path $Carpeta | Out-Null
        $contrasena = New-Contrasena
        Save-Contrasena $contrasena
        Set-Item "Env:$VarClave" $contrasena
        $contrasena = $null
        try {
            Invoke-Programa @('pkey', '-in', $origenArchivo, '-passin', "env:$VarCopia", '-aes-256-cbc',
                '-passout', "env:$VarClave", '-out', $Privada) | Out-Null
            Invoke-Programa @('pkey', '-in', $Privada, '-passin', "env:$VarClave", '-pubout', '-out', $PublicaLocal) | Out-Null
        } catch {
            Remove-Item -Force $ClaveDpapi, $Privada, $PublicaLocal -ErrorAction SilentlyContinue
            throw
        }
        Write-Host "Clave SLH-DSA restaurada en $Carpeta (huella $(Get-Huella $PublicaLocal))."
    }
} finally {
    Clear-Variables
}
