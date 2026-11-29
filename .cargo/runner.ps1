# cargo runner (see .cargo/config.toml): puts the staged engine DLLs
# (veyra_capi, FFmpeg, libdovi) on PATH, then runs the binary with its args.
# The DLLs live in target/<profile>/veyra-runtime, staged by veyra-sys/build.rs.
$exe = $args[0]
$rest = @($args | Select-Object -Skip 1)
$dir = Split-Path -Parent (Resolve-Path $exe)
while ($dir -and -not (Test-Path (Join-Path $dir 'veyra-runtime'))) { $dir = Split-Path -Parent $dir }
if ($dir) { $env:Path = (Join-Path $dir 'veyra-runtime') + ';' + $env:Path }
& $exe @rest
exit $LASTEXITCODE
