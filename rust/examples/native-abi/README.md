# Native ABI host smokes

Build `pg-ffi` in release mode and run either example directly:

```powershell
pwsh -NoProfile -File tools/pg.ps1 -Mode build -Package pg-ffi
python examples/native-abi/python_ctypes_smoke.py target/release/pangloss_ffi.dll tools/fixtures/supplied-lexicon-host-smoke.xml
dotnet restore examples/native-abi/csharp/PanGlossNativeSmoke.csproj --configfile examples/native-abi/NuGet.Config
dotnet build examples/native-abi/csharp/PanGlossNativeSmoke.csproj --configuration Release --no-restore
dotnet run --project examples/native-abi/csharp/PanGlossNativeSmoke.csproj --configuration Release --no-build -- target/release/pangloss_ffi.dll tools/fixtures/supplied-lexicon-host-smoke.xml
```

Use `libpangloss_ffi.so` on Linux or `libpangloss_ffi.dylib` on macOS. Each one adds a stem (`lexicon`) and an
accepted word (`wordLists`) through `hc_service_call`, the one way a host adds a user's words. The examples intentionally
stay close to the C ABI: they pass length-delimited UTF-8 JSON and free every returned buffer and
handle.
