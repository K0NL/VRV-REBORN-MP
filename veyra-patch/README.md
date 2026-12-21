# Changes to Veyra

VRV (REBORN MP) builds [Veyra](https://github.com/Likely7/Veyra-NRVideo)'s engine from source. Veyra is GPL-3.0, so every change VRV makes to it is published here as a patch against the exact upstream commit the build uses.

- **Upstream:** https://github.com/Likely7/Veyra-NRVideo
- **Version:** 2.2.6, tag `v2.2.6` = commit `c1f37dad` ("Prepare Veyra 2.2.6 release notes and GPU-specific download guidance")
- **Patch:** [`vrv-veyra.patch`](vrv-veyra.patch) (17 files: the 16 from 2.2.5, moved onto 2.2.6 unchanged, plus a one-line build fix for builds without ONNX Runtime DirectML)

## Apply it

```powershell
git clone https://github.com/Likely7/Veyra-NRVideo C:\anime-build\veyra
git -C C:\anime-build\veyra checkout v2.2.6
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
| `include/veyra/gfx/NvidiaVrr.h` | **G-SYNC detail.** `vrrFlags()` packs what the NVIDIA driver reports for the screen (G-SYNC possible, requested, active) and what the monitor reports (VRR in its current mode) into bits. VRV uses them to tell "the driver has G-SYNC off for this screen" apart from "requested, not confirmed yet". |
| `include/veyra/engine/EngineController.h`, `src/engine/EngineController.cpp` | Puts those bits in the engine snapshot (`displayVrrFlags`), next to the existing G-SYNC level. |
| `include/veyra/media/NetworkInput.h` | **Streams from this PC.** `localStreamInput()` recognises an HTTP stream served by this PC (VRV's torrent stream), whose bytes can still be arriving. |
| `src/engine/Subtitles.cpp` | The subtitle scan of such a stream waits for its bytes (no 5-second read timeout and no 75-second limit) and probes its format, so subtitles keep coming while a torrent downloads. Web sources keep the old limits. |
| `src/media/DemuxSession.cpp` | Playback of such a stream keeps trying to reconnect for 10 minutes instead of 1, as a torrent can wait that long for a piece from its peers. |
| `apps/veyra/ui/AssSubtitleRenderer.h`, `apps/veyra/ui/AssSubtitleRenderer.cpp` | **Subtitles above the controls.** `render()` takes libass' line position (`ass_set_line_position`): the percent of the frame height that unpositioned bottom lines are raised by. 0, the default, leaves them where the script puts them. |
| `apps/veyra/ui/SubtitleOverlay.cpp` | When the video's bottom edge is under the subtitle view's `bottomMargin` (VRV's fullscreen controls over the picture), ASS dialogue is raised by that much. Signs and other lines with a set position stay where they are. Plain-text subtitles already kept to that margin. |
| `src/pipeline/VfgAmdDmlBackend.cpp` | **Build fix.** 2.2.6 gave `copyOutput` a `hudLayout` argument, but the stand-in used when ONNX Runtime DirectML isn't configured (`VEYRA_ORT_DML_ROOT`, AMD frame generation) still had the old signature, so such builds stopped. The stand-in now takes the argument too. |
