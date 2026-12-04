//! Veyra writes its status and warning messages in Chinese. These are the
//! ones local file playback can show, in English. Messages are matched by
//! piece, so combined messages ("X failed; see the log") translate too.
//! Anything left untranslated is still shown, in a font with Chinese glyphs.

const TABLE: &[(&str, &str)] = &[
    // opening / reading
    ("无法打开视频文件，请检查路径和网络共享是否可访问", "Couldn’t open the video file: check that the path or network share is reachable"),
    ("无法打开视频，请查看诊断", "Couldn’t open the video (see the engine log)"),
    ("无法读取媒体信息，地址可能不是视频", "Couldn’t read the media info: this may not be a video"),
    ("无法分配媒体上下文", "Couldn’t allocate the media context"),
    ("无法保存解码帧，已停止播放", "Couldn’t keep decoded frames; playback stopped"),
    ("该地址没有视频流", "This file has no video stream"),
    ("源视频包含损坏数据，已停止处理", "The video contains damaged data; playback stopped"),
    ("源视频包含损坏画面，已停止处理", "The video contains damaged frames; playback stopped"),
    ("源视频读取失败，已停止处理", "Reading the video failed; playback stopped"),
    ("视频中途改变分辨率，当前文件处理不支持，已安全停止", "The video changed resolution mid-file, which isn’t supported; stopped safely"),
    ("视频初始化失败，请查看对应组件的诊断日志", "Video setup failed (see the engine log)"),
    ("视频呈现队列失败", "The video present queue failed"),
    ("视频尾帧呈现失败，请查看诊断", "Showing the last frame failed (see the engine log)"),
    ("视频尾帧解码失败，已停止处理", "Decoding the last frame failed; stopped"),
    ("视频已播放完毕", "Finished"),
    ("视频解码失败，已停止处理，请检查源文件是否损坏", "Decoding failed; playback stopped. The file may be damaged"),
    ("视频解码或时间戳错误", "Decoding or timestamp error"),
    ("视频读取或候选帧保存失败", "Reading the video or keeping frames failed"),
    ("视频队列或呈现失败；GPU 未报告设备移除，请查看诊断", "Video queue or present failed (the GPU is fine; see the engine log)"),
    ("视频首帧无法解码或没有有效时间戳，请查看诊断", "The first frame couldn’t be decoded or has no timestamp (see the engine log)"),
    ("视频首帧缓存失败", "Keeping the first frame failed"),
    ("视频首帧读取失败", "Reading the first frame failed"),
    ("硬件解码输出格式无法导入，且软件回退失败", "The hardware decoder’s output can’t be used and software decoding failed too"),
    ("若反复出现，可在 设置→播放 把解码改成「软件」", "if this keeps happening, switch decoding to software"),
    ("常见原因是硬件解码器分配内存失败（4K 片源居多）：关闭后重开播放器可恢复", "Usually the hardware decoder ran out of memory (mostly 4K files): close and reopen the video"),
    ("隔行视频画面损坏或尺寸改变，已停止处理", "Interlaced video is damaged or changed size; stopped"),
    ("跳转失败", "Seeking failed"),
    ("音轨切换失败，已保留原音轨", "Switching the audio track failed; kept the current one"),
    ("音频已中断超过 5 秒，已暂停播放，请重新打开该视频", "Audio stopped for over 5 seconds; paused. Reopen the video"),
    ("画面呈现失败", "Presenting the picture failed"),
    ("等待输出纹理释放超时", "Timed out waiting for an output texture"),
    ("播放原画", "Playing the original picture"),
    ("原画预览 · 正在准备增强", "Original picture · preparing enhancements"),
    ("兼容软解", "Software decoding (compatibility)"),
    ("正在初始化GPU与本地运行时…", "Starting the GPU and local runtimes…"),
    ("播放", "Playing"),
    ("已取消", "Cancelled"),
    ("HDR截图已保存：", "HDR screenshot saved: "),
    ("HDR截图保存失败，请查看日志", "Saving the HDR screenshot failed (see the engine log)"),
    ("图片已保存：", "Screenshot saved: "),
    ("保存失败（目标文件可能已存在），播放已保留", "Saving failed (the file may already exist); playback continues"),
    ("执行失败", "Failed"),
    // engine / GPU
    ("D3D12初始化失败，请查看诊断", "Direct3D 12 failed to start (see the engine log)"),
    ("GPU 设备已移除或驱动已重置；请稍后重新连接，可切换 NR 运行库后重试", "The GPU was removed or the driver reset; reopen the video in a moment"),
    ("引擎异常，请查看诊断", "Engine error (see the engine log)"),
    ("任务异常，已停止；请查看诊断", "A task failed and stopped (see the engine log)"),
    ("显存回收后重建失败，请重新打开片源", "Rebuilding after freeing video memory failed; reopen the video"),
    ("显存回收时排空失败", "Draining the GPU while freeing video memory failed"),
    ("显示队列等待失败，垂直同步屏幕队列不再限制；详见日志", "Waiting on the display queue failed; VSync no longer limits it (see the engine log)"),
    ("当前 GPU 不支持所选 NVIDIA 增强", "This GPU doesn’t support the chosen NVIDIA effect"),
    ("当前 GPU 不支持部分所选增强，已关闭不兼容的效果", "This GPU doesn’t support some chosen effects; those were turned off"),
    ("当前为 SDR 预览，HDR 转换未运行", "SDR preview: the HDR conversion isn’t running"),
    ("当前执行器尚不支持此节点顺序，原配置保持不变", "This processing order isn’t supported yet; settings unchanged"),
    // effects
    ("增强初始化失败，继续播放原画。详细原因见日志", "Enhancements failed to start; playing the original picture (see the engine log)"),
    ("增强故障后的基础图重建失败", "Rebuilding the picture after an effect failure failed"),
    ("增强故障恢复排空失败", "Recovering from an effect failure failed"),
    ("初始化失败，已关闭依赖效果；原因见诊断日志", "failed to start; dependent effects were turned off (see the engine log)"),
    ("初始化失败，已改用兼容设置", "failed to start; switched to compatible settings"),
    ("已关闭依赖效果", "dependent effects turned off"),
    ("RTX Video HDR 未能启动：可在设置里关闭该效果，或更新 NVIDIA 驱动", "RTX Video HDR didn’t start: turn it off or update the NVIDIA driver"),
    ("RTX Video HDR 已关闭", "RTX Video HDR is off"),
    ("光流后端不可用：可在设置里改用 AMD FidelityFX 或关闭相关效果", "Optical flow isn’t available: pick AMD FidelityFX or turn the effect off"),
    // Veyra's text predates its experimental RTX 30 (SM86) VFG mode, which its
    // VfgBackend runs since 2026-11-02; the English names it.
    ("NVIDIA VFG 未能启用（需要 Ada / Blackwell 显卡、VFG 运行组件和支持的输出格式），已关闭补帧；原因见日志", "NVIDIA VFG didn’t start (needs an RTX 40/50 GPU, or an RTX 30 in Veyra’s experimental mode, the VFG runtime and a supported output format); frame generation is off (see the engine log)"),
    ("当前显卡和驱动的 VFG 中档发生显存访问错误，已改用低档。", "VFG Medium hit a video memory error on this GPU and driver; switched to Low."),
    ("XeSS 初始化失败；当前为普通呈现", "XeSS failed to start; presenting normally"),
    ("XeSS 呈现失败，已关闭补帧并恢复播放；错误码见日志", "XeSS present failed; frame generation is off (see the engine log)"),
    ("XeSS 呈现失败，正在恢复基础播放；错误码见日志", "XeSS present failed; returning to normal playback (see the engine log)"),
    ("XeSS 未启用：运行时或设备不兼容；当前为普通呈现", "XeSS is off: runtime or GPU not compatible; presenting normally"),
    ("XeSS 未能启用，已恢复上一套参数", "XeSS didn’t start; previous settings restored"),
    ("FSR 3.1 帧生成未能启用，已恢复上一套参数", "FSR 3.1 frame generation didn’t start; previous settings restored"),
    ("AMD FSR 帧生成上限为 2X；请求未应用", "AMD FSR frame generation goes up to 2X; not applied"),
    ("RIFE 未能启用（需要 runtime/rife 运行组件和 SDR 输出），已关闭补帧；原因见日志", "RIFE didn’t start (needs its runtime and SDR output); frame generation is off (see the engine log)"),
    ("运行失败，已关闭对应效果；错误码见日志", "An effect failed and was turned off (see the engine log)"),
    ("英伟达低延迟：驱动每帧等待过长，本次播放已关闭；当前使用低排队", "NVIDIA low latency: the driver waited too long per frame, so it’s off for this video"),
    ("英伟达低延迟调用失败，当前使用低排队；详见日志", "NVIDIA low latency failed; using a short queue (see the engine log)"),
    ("英伟达低延迟调用及撤销失败；请关闭视频后重试", "NVIDIA low latency failed; close the video and try again"),
    ("自动NR切档失败", "Switching the automatic denoise level failed"),
    ("自动NR实例池不可用，保留1080p NR", "Automatic denoise isn’t available; keeping 1080p denoise"),
    ("当前配置未启用自动NR，保留1080p NR", "Automatic denoise is off; keeping 1080p denoise"),
    ("原生NR（性能成本较高）", "Native denoise (costs more GPU time)"),
    ("原生 HDR 输入，无需 SDR 转 HDR", "HDR source: no SDR-to-HDR conversion needed"),
    ("预览：SDR 转 HDR 已运行", "SDR-to-HDR conversion is running"),
    ("SDR → SDR（HDR显示未启用）", "SDR → SDR (Windows HDR is off)"),
    ("HDR输入 · HDR保留增强/显示", "HDR source · kept HDR"),
    ("HDR输入 · SDR色调映射后增强/显示（1000nit参考峰值）", "HDR source · tone-mapped to SDR (1000-nit reference)"),
    ("低延迟 · NR先行后超分", "Low latency · denoise before upscaling"),
    ("去隔行处理失败，请查看诊断", "Deinterlacing failed (see the engine log)"),
    ("去隔行组件不可用或不支持当前格式；请关闭去隔行或改用软解", "Deinterlacing isn’t available for this format; turn it off or use software decoding"),
    ("Dolby Vision 配置信息不完整", "Dolby Vision metadata is incomplete"),
    // settings
    ("整套设置无效，未应用任何字段", "These settings are invalid; nothing was applied"),
    ("设置应用失败，已恢复上一套参数", "Applying the settings failed; previous settings restored"),
    ("参数执行失败，已整套回滚", "The settings failed and were rolled back"),
    ("参数回滚失败，已停止", "Rolling back the settings failed; stopped"),
    ("后端切换失败，已恢复上一套参数", "Switching the method failed; previous settings restored"),
    ("这套参数需要重建管线，已回到上一套数值", "These settings need a pipeline rebuild; previous values restored"),
    ("设置失败且旧资源恢复失败，已停止", "Settings failed and recovery failed; stopped"),
    // pieces
    // The resolutions line: "输入 W×H / 底图 W×H / NR W×H / 光流 W×H / FG与输出 W×H | mode".
    ("原画预览 · 正在准备增强", "Original picture · preparing enhancements"),
    ("实时内部处理并回填", "processed internally, then filled back"),
    // "此显卡最多支持 {}X 帧生成；请求未应用": a multiplier above what the GPU allows (RTX 40: DLSS FG 2X).
    ("此显卡最多支持", "This graphics card supports up to"),
    ("X 帧生成", "X frame generation"),
    ("请求未应用", "the request wasn’t applied"),
    ("FG与输出", "FG/output"),
    ("输入 ", "Input "),
    ("底图", "work"),
    ("光流", "flow"),
    ("；详细原因见日志", " (see the engine log)"),
    ("原因见日志", "see the engine log"),
    ("详见日志", "see the engine log"),
    ("请查看诊断", "see the engine log"),
    ("已关闭补帧", "frame generation is off"),
    ("已恢复上一套参数", "previous settings restored"),
    ("已停止", "stopped"),
];

const PUNCT: &[(&str, &str)] = &[("，", ", "), ("；", "; "), ("。", ". "), ("：", ": "), ("（", " ("), ("）", ")"), ("、", ", "), ("「", "“"), ("」", "”")];

pub fn has_cjk(s: &str) -> bool {
    s.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c) || ('\u{3000}'..='\u{303f}').contains(&c) || ('\u{ff00}'..='\u{ffef}').contains(&c))
}

/// English for Veyra's message (unchanged when it is already English).
pub fn english(s: &str) -> String {
    if !has_cjk(s) {
        return s.to_string();
    }
    let mut out = s.to_string();
    // Longest pieces first, so whole messages win over their parts.
    let mut table: Vec<&(&str, &str)> = TABLE.iter().collect();
    table.sort_by_key(|(cn, _)| std::cmp::Reverse(cn.chars().count()));
    for (cn, en) in table {
        if out.contains(cn) {
            out = out.replace(cn, en);
        }
    }
    for (cn, en) in PUNCT {
        out = out.replace(cn, en);
    }
    // Pieces can leave doubled spaces where they joined.
    while out.contains("  ") {
        out = out.replace("  ", " ");
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_whole_and_combined_messages() {
        assert_eq!(english("视频已播放完毕"), "Finished");
        assert_eq!(english("RTX Video SR 初始化失败，已关闭依赖效果；原因见诊断日志"), "RTX Video SR failed to start; dependent effects were turned off (see the engine log)");
        assert_eq!(english("already English"), "already English");
        assert!(!has_cjk(&english("无法打开视频文件，请检查路径和网络共享是否可访问")));
        assert_eq!(
            english("播放 | 输入 1920×1080 / 底图 3840×2160 / NR 1920×1080 / 光流 960×540 / FG与输出 3840×2160 | 实时内部处理并回填"),
            "Playing | Input 1920×1080 / work 3840×2160 / NR 1920×1080 / flow 960×540 / FG/output 3840×2160 | processed internally, then filled back"
        );
        assert_eq!(english("HDR输入 · HDR保留增强/显示"), "HDR source · kept HDR");
        assert_eq!(english("此显卡最多支持 2X 帧生成；请求未应用"), "This graphics card supports up to 2X frame generation; the request wasn’t applied");
        assert_eq!(english("AMD FSR 帧生成上限为 2X；请求未应用"), "AMD FSR frame generation goes up to 2X; not applied");
    }
}
