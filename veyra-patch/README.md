# Changes to Veyra

VRV (REBORN MP) builds [Veyra](https://github.com/Likely7/Veyra-NRVideo)'s engine from source. Veyra is GPL-3.0, so every change VRV makes to it is published here as a patch against the exact upstream commit the build uses.

- **Upstream:** https://github.com/Likely7/Veyra-NRVideo
- **Commit:** `52481824` ("Add verified fallback routes for live translation models")
- **Patch:** [`vrv-veyra.patch`](vrv-veyra.patch) (7 files)

## Apply it

```powershell
git clone https://github.com/Likely7/Veyra-NRVideo C:\anime-build\veyra
git -C C:\anime-build\veyra checkout 52481824
git -C C:\anime-build\veyra apply <path to this repo>\veyra-patch\vrv-veyra.patch
```

## What it changes

| File | Change |
|---|---|
| `CMakeLists.txt` | Adds VRV's C bridge (`engine/capi` in this repo) as a subproject when `VRV_CAPI_DIR` is set. Without that variable nothing changes. |
| `shaders/VideoDenoise.hlsl` | **Debanding.** Ring sampling on sqrt(linear) values with a threshold that halves per ring, then a little static grain. Same idea as mpv's `deband` filter (after flash3kyuu), written from scratch. Runs in Veyra's existing source-size denoise pass, so it costs no extra pass or copy. |
| `include/veyra/engine/VideoDenoiseSettings.h` | Three new settings for it (`debandThreshold`, `debandRange`, `debandGrain`), with range checks. A threshold of 0 means off, which is the default. |
| `src/pipeline/EnhanceGraph.cpp` | Passes those three values to the shader (5 → 8 constants; the pass already reserved 8). |
| `include/veyra/sink/AudioLeveler.h` (new) | **Loudness levelling / night mode.** A channel-linked feed-forward compressor with makeup gain and a soft ceiling below full scale. Makeup fades out below −50 dB so hiss isn't lifted. |
| `include/veyra/sink/WasapiAudioSink.h`, `src/sink/WasapiAudioSink.cpp` | Run the leveller in the WASAPI renderer, before the user's volume, plus a process-wide on/off switch (`setAudioLeveling`). Switching applies on the next render period, with no rebuild or glitch. |
