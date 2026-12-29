// SENSE 的离线 OCR 辅助程序：读一张 PNG，用系统 Vision 识别文字与位置。
//
// 为什么单独一个二进制：Vision 只有 Swift/ObjC 接口，Rust 侧用 objc2 绑定
// 易碎且难调；这里用 swiftc 在构建时编译成 sidecar，运行时不依赖工具链。
// 不联网、不上传图片、不花钱。
//
// 识别语言：中文优先、英文优先各识别一遍，图里有真中文用前一遍，否则用后一遍，见 `pickRecognition`。
// 前两遍没把图里的字读明白时（文字区域检测器找到的区域大半没被读出来），再补第三遍（自动识别语言）：
// 日文假名、韩文、阿拉伯文、泰文只有它读得出来，读出了真的这几种文字才改用它，见 `shouldTryAutomaticLanguage` / `hasForeignText`。
// 希伯来文、印地文、希腊文 Vision 不支持，哪种设置都读不出来。
//
// 用法：sense-ocr <png 路径>
//       sense-ocr --selftest        （自检像素分析与语言挑选，不碰 Vision）
// 输出：JSON 数组，坐标是图片像素、原点左上：
//       [{"text":..., "x":..., "y":..., "w":..., "h":..., "conf":...,
//         "words":[{"t":..., "x":..., "w":...}],   // 逐词框（译文字号要按它反推）
//         "bg":[r,g,b], "fg":[r,g,b],              // 这一行底下的底色与文字颜色（sRGB）
//         "ink":{"x":...,"y":...,"w":...,"h":...}, // 原文笔画的紧包围盒（含越出 Vision 框的部分）
//         "room": <像素>,                          // 笔画右边到下一个非底色像素的空白宽度
//         "room_left": <像素>,                     // 笔画左边的空白宽度（从右往左的文字的译文往这边延伸）
//         "cover":{"x":...,"y":...,"w":...,"h":...}}] // 允许遮盖的范围：笔画外扩一点，碰到别的东西就停
// words / bg / fg / ink / room / room_left / cover 都可能缺省：分析不出来就不给，使用方要能退回旧做法。

import AppKit
import Foundation
import ImageIO
import NaturalLanguage
import UniformTypeIdentifiers
import Vision

// MARK: - 像素分析

/// 整数像素矩形，原点左上。
struct PixelRect: Equatable {
    var x: Int
    var y: Int
    var w: Int
    var h: Int
    var right: Int { x + w }
    var bottom: Int { y + h }
}

/// 判断 CGImage 是否带透明通道格式标记。
func cgHasAlpha(_ cg: CGImage) -> Bool {
    switch cg.alphaInfo {
    case .none, .noneSkipFirst, .noneSkipLast:
        return false
    default:
        return true
    }
}

/// `[P1-4 / R2-P2-1 / R3]` 快速检测带 alpha 通道的 PNG 是否**真的存在半透明/全透明像素**（含大图局部窄条透明）。
/// 大图（>4MP，如 4K/6K XDR）采用 256×256（256KB）RGBA 区域平均缩采样（`.medium`），既避免 `CGDataProviderCopyData` 复制 81MB 放大峰值内存，
/// 又消除 64×64 最近邻采样跳过 20–35px 局部透明条的盲区；小/中图在 `autoreleasepool` 内用 256 网格稀疏直读（<0.2ms），兼容 big/little-endian。
func cgHasTransparentPixels(_ cg: CGImage) -> Bool {
    guard cgHasAlpha(cg) else { return false }
    let w = cg.width
    let h = cg.height
    guard w > 0, h > 0 else { return false }
    return autoreleasepool {
        if w * h > 4_000_000, let space = CGColorSpace(name: CGColorSpace.sRGB) {
            let sw = min(w, 256)
            let sh = min(h, 256)
            var rgbaBuf = [UInt8](repeating: 0, count: sw * sh * 4)
            let ok = rgbaBuf.withUnsafeMutableBytes { raw -> Bool in
                guard let ctx = CGContext(
                    data: raw.baseAddress,
                    width: sw,
                    height: sh,
                    bitsPerComponent: 8,
                    bytesPerRow: sw * 4,
                    space: space,
                    bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue
                ) else { return false }
                ctx.interpolationQuality = .medium
                ctx.draw(cg, in: CGRect(x: 0, y: 0, width: sw, height: sh))
                return true
            }
            if ok {
                var idx = 3
                while idx < rgbaBuf.count {
                    if rgbaBuf[idx] < 252 { return true }
                    idx += 4
                }
                return false
            }
        }
        if cg.bitsPerComponent == 8 && cg.bitsPerPixel == 32,
           let provider = cg.dataProvider,
           let cfData = provider.data,
           let ptr = CFDataGetBytePtr(cfData) {
            let len = CFDataGetLength(cfData)
            let bpr = cg.bytesPerRow
            let alphaOffset: Int?
            switch cg.byteOrderInfo {
            case .orderDefault, .order32Big:
                switch cg.alphaInfo {
                case .first, .premultipliedFirst: alphaOffset = 0
                case .last, .premultipliedLast: alphaOffset = 3
                default: alphaOffset = nil
                }
            case .order32Little:
                switch cg.alphaInfo {
                case .first, .premultipliedFirst: alphaOffset = 3
                case .last, .premultipliedLast: alphaOffset = 0
                default: alphaOffset = nil
                }
            default:
                alphaOffset = nil
            }
            if let aOff = alphaOffset, bpr >= w * 4, len >= (h - 1) * bpr + w * 4 {
                // 先查四角（透明底 PNG 几乎 100% 首像素命中）
                let corners = [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)]
                for (cx, cy) in corners {
                    if ptr[cy * bpr + cx * 4 + aOff] < 250 { return true }
                }
                // 再按细网格采样内部（步长封顶 16px，避免极端细长图如 400×9000 跳过局部窄条透明，<0.3ms，零拷贝）
                let stepX = min(16, max(1, w / 256))
                let stepY = min(16, max(1, h / 256))
                var y = 0
                while y < h {
                    let rowBase = y * bpr + aOff
                    var x = 0
                    while x < w {
                        if ptr[rowBase + x * 4] < 250 { return true }
                        x += stepX
                    }
                    y += stepY
                }
                return false
            }
        }
        return true
    }
}

/// 一张图的 RGB 像素（sRGB，每像素 4 字节，第 4 字节不用），第 0 行在最上面。
///
/// 一律先转进 sRGB 再读：截图带的是显示器的色彩空间（新 Mac 多半是 Display P3），
/// 把 P3 的数字当 sRGB 用，饱和的底色会发灰。交给 CoreGraphics 做色彩匹配，读到的就是网页里同一个颜色该写的值。
struct Raster {
    let width: Int
    let height: Int
    let bytes: [UInt8]

    init?(cgImage: CGImage, hasTransparency: Bool? = nil) {
        let width = cgImage.width
        let height = cgImage.height
        // 像素数封顶：一张图要占 4 字节 × 像素数的内存，分配失败会让整个 OCR 进程崩掉。
        // 4000 万像素（8K × 5K）以内的屏幕截图都够用，更大的不做像素分析，使用方退回「只有文字和位置」的旧做法
        guard width > 0, height > 0, width <= 20_000, height <= 20_000, width * height <= 40_000_000,
              let space = CGColorSpace(name: CGColorSpace.sRGB) else { return nil }
        var buffer = [UInt8](repeating: 0, count: width * height * 4)
        let hasTransparent = hasTransparency ?? cgHasTransparentPixels(cgImage)
        let drawn = buffer.withUnsafeMutableBytes { raw -> Bool in
            guard let context = CGContext(
                data: raw.baseAddress,
                width: width,
                height: height,
                bitsPerComponent: 8,
                bytesPerRow: width * 4,
                space: space,
                bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue
            ) else { return false }
            if hasTransparent {
                // [P2-5] 仅对真实含透明像素的 PNG 先铺中性灰底 (128,128,128)，与 materializeCrop 保持一致，不透明像素会被原样覆盖
                context.setFillColor(red: 0.5, green: 0.5, blue: 0.5, alpha: 1)
                context.fill(CGRect(x: 0, y: 0, width: width, height: height))
            }
            context.draw(cgImage, in: CGRect(x: 0, y: 0, width: width, height: height))
            return true
        }
        guard drawn else { return nil }
        self.width = width
        self.height = height
        self.bytes = buffer
    }

    @inline(__always)
    func rgb(_ x: Int, _ y: Int) -> (Int, Int, Int) {
        let index = (y * width + x) * 4
        return (Int(bytes[index]), Int(bytes[index + 1]), Int(bytes[index + 2]))
    }

    /// 把矩形夹进图片；夹完是空的就返回 nil。
    func clip(_ rect: PixelRect) -> PixelRect? {
        let left = max(0, rect.x)
        let top = max(0, rect.y)
        let right = min(width, rect.right)
        let bottom = min(height, rect.bottom)
        guard right > left, bottom > top else { return nil }
        return PixelRect(x: left, y: top, w: right - left, h: bottom - top)
    }
}

/// 一行文字底下的样式：给覆盖层「原位替换」用。
struct LineStyle {
    var bg: (Int, Int, Int)
    var fg: (Int, Int, Int)?
    var ink: PixelRect?
    var room: Int
    /// 允许遮盖的范围：笔画外扩一点（盖住抗锯齿的毛边），但每一侧只扩到下一个非底色像素为止
    var cover: PixelRect?
    /// 笔画左边到上一个非底色像素的空白宽度。从右往左的文字（阿拉伯文、希伯来文）的译文要往这片空白里延伸
    var roomLeft: Int = 0
}

@inline(__always)
func colorDistance(_ a: (Int, Int, Int), _ b: (Int, Int, Int)) -> Int {
    abs(a.0 - b.0) + abs(a.1 - b.1) + abs(a.2 - b.2)
}

/// 一串颜色里，沿这个方向是不是「平滑地、均匀地变了一大截」——渐变，而不是「某处一步换了颜色」（色块的边）。
/// 首尾差得够多（≥ 30），且最大的一步不超过总变化的 6 成：渐变每一步只变一点，色块的边是一步变完。
func isSmoothGradient(_ colors: [(Int, Int, Int)]) -> Bool {
    guard colors.count >= 4, let first = colors.first, let last = colors.last else { return false }
    let total = colorDistance(first, last)
    guard total >= 30 else { return false }
    var biggest = 0
    for index in 1..<colors.count { biggest = max(biggest, colorDistance(colors[index - 1], colors[index])) }
    return biggest * 10 <= total * 6
}

/// 分析 Vision 框住的一行文字：底色、文字颜色、笔画的紧包围盒、笔画右边的空白、允许遮盖的范围。
///
/// 术语：`base` 是 Vision 的框；`window` 是框往四周外扩一圈留白（横向 max(4, h/2)、竖向 max(3, h/4)，含框内）。
/// - 底色取整个窗口里「出现最多的颜色」：文字笔画占不到一半，众数就是底色（框外的留白也算进来，
///   所以笔画占了框 8 成的粗体字也不会把众数拉成字色）。
/// - 笔画 = 与底色差得够多的像素；阈值跟着这一块的最大反差走，浅灰字和白字都认得出来，抗锯齿的淡边也算上
///   （淡边没盖住的话，译文四周会留一圈原文的毛边）。
/// - 线条不是笔画：「把 Vision 框的每一列（或每一行）都占满」的行 / 列——表格线、分隔线、隔壁色块的边——不算。
///   文字的行里总有字间缝，竖笔上下也总还留着框的空边，所以这个判据不会误伤 M、l 这样的高竖笔；
///   而线条哪怕从框的一侧一直延伸出去也逃不掉（早先按「横穿整个窗口」判断，起点落在窗口里的表格线就漏了）。
/// - Vision 的框偏紧，笔画有时会越出去（斜体、字尾）：框边外面紧挨着的一行 / 一列还有笔画就接着往外长，
///   长到空行 / 空列为止，最多长 max(2, 行高/8) 个像素——不能一路长进隔壁那一行。
/// - 渐变底：底色不是单一颜色。底色改取两端的平均色——远端离它最多是总变化的一半，只要这个一半不超过笔画阈值，
///   上面的分析照样成立；总变化 ≥ 2 倍阈值时远端会被当成笔画，分析不可信，这时保守处理：
///   整个框外扩着盖，不给笔画包围盒和字色（前端按底色的明暗选黑 / 白字）。
/// 分析不出来（框在图外）返回 nil；区域里没有笔画时只给底色。
func analyzeLine(_ raster: Raster, box: PixelRect) -> LineStyle? {
    guard let base = raster.clip(box) else { return nil }
    let marginX = max(4, base.h / 2)
    let marginY = max(3, base.h / 4)
    guard let window = raster.clip(PixelRect(
        x: base.x - marginX, y: base.y - marginY, w: base.w + 2 * marginX, h: base.h + 2 * marginY
    )) else { return nil }
    let pad = max(2, base.h / 8)

    // 0. 渐变底：看框外的留白带（文字不会进到那里）。沿长边均匀取 8 处，每处取中位数颜色，看底色是不是平滑地变了一大截
    func median(_ values: [Int]) -> Int { values.sorted()[values.count / 2] }
    func sample(_ x: Int, _ y: Int) -> (Int, Int, Int) { raster.rgb(x, y) }
    func horizontalProfile(rows: Range<Int>) -> [(Int, Int, Int)]? {
        guard rows.count >= 2, window.w >= 8 else { return nil }
        return (0..<8).map { step in
            let x = window.x + (window.w - 1) * step / 7
            let pixels = rows.map { sample(x, $0) }
            return (median(pixels.map { $0.0 }), median(pixels.map { $0.1 }), median(pixels.map { $0.2 }))
        }
    }
    func verticalProfile(columns: Range<Int>) -> [(Int, Int, Int)]? {
        guard columns.count >= 2, window.h >= 8 else { return nil }
        return (0..<8).map { step in
            let y = window.y + (window.h - 1) * step / 7
            let pixels = columns.map { sample($0, y) }
            return (median(pixels.map { $0.0 }), median(pixels.map { $0.1 }), median(pixels.map { $0.2 }))
        }
    }
    let profiles = [
        horizontalProfile(rows: window.y..<base.y),
        horizontalProfile(rows: base.bottom..<window.bottom),
        verticalProfile(columns: window.x..<base.x),
        verticalProfile(columns: base.right..<window.right),
    ]
    // 渐变的两端颜色（阈值要等下面算出来才能决定算不算数）
    let gradientEnds: (first: (Int, Int, Int), last: (Int, Int, Int))? = profiles.compactMap { $0 }
        .first(where: isSmoothGradient)
        .flatMap { profile in profile.first.flatMap { first in profile.last.map { (first, $0) } } }

    // 1. 底色：量化到每通道 4 位，数最多的那一格，再取这一格里真实像素的均值
    var counts = [Int](repeating: 0, count: 4096)
    var sumR = [Int](repeating: 0, count: 4096)
    var sumG = [Int](repeating: 0, count: 4096)
    var sumB = [Int](repeating: 0, count: 4096)
    for y in window.y..<window.bottom {
        for x in window.x..<window.right {
            let (r, g, b) = raster.rgb(x, y)
            let key = ((r >> 4) << 8) | ((g >> 4) << 4) | (b >> 4)
            counts[key] += 1
            sumR[key] += r
            sumG[key] += g
            sumB[key] += b
        }
    }
    var best = 0
    for key in 1..<4096 where counts[key] > counts[best] { best = key }
    let n = max(1, counts[best])
    var bg = (sumR[best] / n, sumG[best] / n, sumB[best] / n)
    // 这一格里某个精确颜色占了一半以上（纯色底）：用它本身，不用均值——
    // 均值会被格子里靠近边缘的淡色拉偏一两级（白底算成 254），遮盖块和原来的底差一点点就是一块看得见的补丁
    var exact: [UInt32: Int] = [:]
    for y in window.y..<window.bottom {
        for x in window.x..<window.right {
            let (r, g, b) = raster.rgb(x, y)
            guard ((r >> 4) << 8) | ((g >> 4) << 4) | (b >> 4) == best else { continue }
            exact[UInt32(r) << 16 | UInt32(g) << 8 | UInt32(b), default: 0] += 1
        }
    }
    // 并列时取数值小的，别让字典的遍历顺序决定结果
    if let top = exact.max(by: { $0.value != $1.value ? $0.value < $1.value : $0.key > $1.key }), top.value * 2 > n {
        bg = (Int(top.key >> 16), Int((top.key >> 8) & 0xff), Int(top.key & 0xff))
    }

    // 渐变底：用两端的平均色当底色，比「出现最多的那一格」更能代表整行。
    // 但出现最多的那一格要是占了窗口一半以上，底色其实是平的——框外的留白带只是碰上了容器的软边（圆角、阴影），
    // 或紧排文字里邻行的字形，形式上像渐变而已。这时误判的后果很糟（底色换成两端的平均，颜色整个反过来），不能当渐变。
    // 真渐变的颜色摊在好几格里（每格跨 16 级，一条 255 级的渐变每格只占几个百分点），到不了一半
    let flatShare = counts[best] * 2 > window.w * window.h
    var gradientMiddle: (Int, Int, Int)?
    if let ends = gradientEnds, !flatShare {
        let middle = ((ends.first.0 + ends.last.0) / 2, (ends.first.1 + ends.last.1) / 2, (ends.first.2 + ends.last.2) / 2)
        bg = middle
        gradientMiddle = middle
    }

    // 2. 笔画阈值
    var maxDistance = 0
    for y in window.y..<window.bottom {
        for x in window.x..<window.right {
            maxDistance = max(maxDistance, colorDistance(raster.rgb(x, y), bg))
        }
    }
    // 反差太小：几乎是纯色，没有可见的文字
    guard maxDistance >= 24 else { return LineStyle(bg: bg, fg: nil, ink: nil, room: 0, cover: nil) }
    let threshold = min(60, max(18, maxDistance * 12 / 100))
    func isInk(_ x: Int, _ y: Int) -> Bool { colorDistance(raster.rgb(x, y), bg) > threshold }

    // 渐变得太厉害（总变化 ≥ 2 倍阈值）：远端离平均色也超过阈值，会被当成笔画，下面的分析不可信，保守处理
    if let ends = gradientEnds, let middle = gradientMiddle, colorDistance(ends.first, ends.last) >= 2 * threshold {
        let cover = raster.clip(PixelRect(x: base.x - pad, y: base.y - pad, w: base.w + 2 * pad, h: base.h + 2 * pad))
        return LineStyle(bg: middle, fg: nil, ink: nil, room: 0, cover: cover)
    }

    // 贯穿整个 Vision 框的线：把框的每一列（或每一行）都占满的，不是文字，是表格线、分隔线、隔壁色块的边。
    // 文字的行里总有字间缝，竖笔上下也总还留着框的空边（Vision 的框两头各留 1–2 像素），M、l 这样的高竖笔也填不满。
    // （一开始按「占框高 9 成以上」判断，13px 的字框只有 12px 高，M 的竖笔占 92%，被误当成了分隔线）
    func isFullRow(_ y: Int) -> Bool {
        guard y >= 0, y < raster.height else { return false }
        for x in base.x..<base.right where !isInk(x, y) { return false }
        return true
    }
    func isFullColumn(_ x: Int) -> Bool {
        guard x >= 0, x < raster.width else { return false }
        for y in base.y..<base.bottom where !isInk(x, y) { return false }
        return true
    }
    // 但「占满框」还不够：大图上 Vision 的框常比字形矮，N、H、d、l 的竖笔和下划线也能占满一个框，
    // 它们最多越出框一点点；真正的线（表格线、色块的边）会一直延伸出去。所以线条 = 占满框，并且离框 max(4, 行高/2) 远的地方
    // 仍有笔画。包围盒和「往外长」只排除线条；字色统计仍排除所有占满框的（输入框里的竖线不该拉亮字色）
    let lineExtent = max(4, base.h / 2)
    func isLineRow(_ y: Int) -> Bool {
        guard isFullRow(y) else { return false }
        let before = base.x - lineExtent, after = base.right + lineExtent - 1
        return (before >= 0 && isInk(before, y)) || (after < raster.width && isInk(after, y))
    }
    func isLineColumn(_ x: Int) -> Bool {
        guard isFullColumn(x) else { return false }
        let above = base.y - lineExtent, below = base.bottom + lineExtent - 1
        return (above >= 0 && isInk(x, above)) || (below < raster.height && isInk(x, below))
    }

    // 区间下界大于上界时 Swift 的 `..<` 会直接崩溃，先判断
    func rowHasText(_ y: Int, _ x0: Int, _ x1: Int) -> Bool {
        guard y >= 0, y < raster.height, !isLineRow(y) else { return false }
        let low = max(0, x0), high = min(raster.width, x1)
        guard low < high else { return false }
        for x in low..<high where isInk(x, y) { return true }
        return false
    }
    func columnHasText(_ x: Int, _ y0: Int, _ y1: Int) -> Bool {
        guard x >= 0, x < raster.width, !isLineColumn(x) else { return false }
        let low = max(0, y0), high = min(raster.height, y1)
        guard low < high else { return false }
        for y in low..<high where isInk(x, y) { return true }
        return false
    }
    /// 这一列 / 行有没有任何与底色不同的像素（量右边的空白、外扩遮盖范围用：色块、分隔线都算「不空」）
    func columnHasAnyInk(_ x: Int, _ y0: Int, _ y1: Int) -> Bool {
        guard x >= 0, x < raster.width else { return false }
        let low = max(0, y0), high = min(raster.height, y1)
        guard low < high else { return false }
        for y in low..<high where isInk(x, y) { return true }
        return false
    }
    func rowHasAnyInk(_ y: Int, _ x0: Int, _ x1: Int) -> Bool {
        guard y >= 0, y < raster.height else { return false }
        let low = max(0, x0), high = min(raster.width, x1)
        guard low < high else { return false }
        for x in low..<high where isInk(x, y) { return true }
        return false
    }

    // 3. 笔画越出 Vision 框的部分：先竖着、再横着，往外长。
    //    长度封顶在行高的 1/8（最少 2 像素）：Vision 的框最多漏一两个像素，
    //    不封顶的话，紧挨着的边线、按钮边、隔壁一行都会被当成「这一行的笔画」长进来
    let reach = max(2, base.h / 8)
    var grown = base
    var steps = 0
    while steps < reach, rowHasText(grown.y - 1, grown.x, grown.right) { grown.y -= 1; grown.h += 1; steps += 1 }
    steps = 0
    while steps < reach, rowHasText(grown.bottom, grown.x, grown.right) { grown.h += 1; steps += 1 }
    steps = 0
    while steps < reach, columnHasText(grown.x - 1, grown.y, grown.bottom) { grown.x -= 1; grown.w += 1; steps += 1 }
    steps = 0
    while steps < reach, columnHasText(grown.right, grown.y, grown.bottom) { grown.w += 1; steps += 1 }
    guard let area = raster.clip(grown) else { return LineStyle(bg: bg, fg: nil, ink: nil, room: 0, cover: nil) }

    // 4. 紧包围盒与文字颜色：只数不是线条的行和列上的笔画像素（先把 area 里每行每列是不是线条算好，别在内层循环里重复算）
    let fullRows = (area.y..<area.bottom).map { isFullRow($0) }
    let fullColumns = (area.x..<area.right).map { isFullColumn($0) }
    let lineRows = (area.y..<area.bottom).map { isLineRow($0) }
    let lineColumns = (area.x..<area.right).map { isLineColumn($0) }
    var minX = Int.max, minY = Int.max, maxX = Int.min, maxY = Int.min
    var inkCount = 0
    var histogram = [Int](repeating: 0, count: 766)
    for y in area.y..<area.bottom where !lineRows[y - area.y] {
        for x in area.x..<area.right where !lineColumns[x - area.x] {
            let distance = colorDistance(raster.rgb(x, y), bg)
            guard distance > threshold else { continue }
            minX = min(minX, x); maxX = max(maxX, x)
            minY = min(minY, y); maxY = max(maxY, y)
            inkCount += 1
            // 字色统计用严格版：占满框的竖笔虽然算笔画，但输入框里那种占满框的竖线不能拉亮字色
            if !fullRows[y - area.y] && !fullColumns[x - area.x] { histogram[min(distance, 765)] += 1 }
        }
    }
    guard inkCount > 0 else { return LineStyle(bg: bg, fg: nil, ink: nil, room: 0, cover: nil) }
    let ink = PixelRect(x: minX, y: minY, w: maxX - minX + 1, h: maxY - minY + 1)

    // 文字颜色 = 反差最大的那 20% 笔画像素的均值（抗锯齿的过渡色不算数）
    let statCount = histogram.reduce(0, +)
    let wanted = max(3, statCount / 5)
    var cut = 765
    var collected = 0
    while cut > threshold {
        collected += histogram[cut]
        if collected >= wanted { break }
        cut -= 1
    }
    var fr = 0, fg = 0, fb = 0, fn = 0
    for y in ink.y..<ink.bottom where !fullRows[y - area.y] {
        for x in ink.x..<ink.right where !fullColumns[x - area.x] {
            let pixel = raster.rgb(x, y)
            guard colorDistance(pixel, bg) >= cut else { continue }
            fr += pixel.0; fg += pixel.1; fb += pixel.2; fn += 1
        }
    }
    let foreground: (Int, Int, Int)? = fn > 0 ? (fr / fn, fg / fn, fb / fn) : nil

    // 5. 右边的空白：从笔画右端往右数，一直是底色的列有多少。译文比原文长时，可以往这片空白里延伸
    var room = 0
    var column = ink.right
    while column < raster.width, !columnHasAnyInk(column, ink.y, ink.bottom) {
        room += 1
        column += 1
    }

    // 5b. 左边的空白：同上，从笔画左端往左数。从右往左的文字顶着右边，空白在左边
    var roomLeft = 0
    var leftColumn = ink.x - 1
    while leftColumn >= 0, !columnHasAnyInk(leftColumn, ink.y, ink.bottom) {
        roomLeft += 1
        leftColumn -= 1
    }

    // 6. 允许遮盖的范围：笔画往外扩一点（盖住抗锯齿的毛边），外扩量按行高定（最少 2 像素），
    //    但每一侧只扩到下一个非底色像素为止——遮盖块只许盖原文，不许盖到隔壁的色块、分隔线、图标上
    var padLeft = 0, padRight = 0, padTop = 0, padBottom = 0
    while padLeft < pad, ink.x - padLeft - 1 >= 0, !columnHasAnyInk(ink.x - padLeft - 1, ink.y, ink.bottom) { padLeft += 1 }
    while padRight < pad, ink.right + padRight < raster.width, !columnHasAnyInk(ink.right + padRight, ink.y, ink.bottom) { padRight += 1 }
    while padTop < pad, ink.y - padTop - 1 >= 0, !rowHasAnyInk(ink.y - padTop - 1, ink.x, ink.right) { padTop += 1 }
    while padBottom < pad, ink.bottom + padBottom < raster.height, !rowHasAnyInk(ink.bottom + padBottom, ink.x, ink.right) { padBottom += 1 }
    let cover = PixelRect(x: ink.x - padLeft, y: ink.y - padTop, w: ink.w + padLeft + padRight, h: ink.h + padTop + padBottom)
    return LineStyle(bg: bg, fg: foreground, ink: ink, room: room, cover: cover, roomLeft: roomLeft)
}

// MARK: - 识别语言的挑选

/// 文字里有没有「连续两个以上的汉字」。
///
/// Vision 以 `recognitionLanguages` 的第一个语言为主，两种顺序各有毛病：
///  · `en-US` 在前：英文最准，但中文整行读不出来——读成乱码（`+ ST22193`）或者干脆丢掉；
///  · `zh-Hans` 在前：中文读得出来，但英文略差（`API`→`APl`、`(BETA)`→`（BETA）`），
///    而且图标、星级会被读成汉字——菜单图标成了「三」、复选框成了「口」、★★★★★ 成了「大實女實」——
///    不含中文的英文截图里也会冒出汉字，下游据此判断翻译方向时会被带偏。
/// 所以两遍都识别，再挑一遍用，见 `pickRecognition`。真中文基本都是词、汉字连着出现，这是挑选的第一道筛子。
func hasChineseRun(_ text: String) -> Bool {
    var run = 0
    for scalar in text.unicodeScalars {
        if isHan(scalar) {
            run += 1
            if run >= 2 { return true }
        } else {
            run = 0
        }
    }
    return false
}

/// 汉字（含扩展 A 和兼容汉字；扩展 B 以后的生僻字不算）。
func isHan(_ scalar: Unicode.Scalar) -> Bool {
    switch scalar.value {
    case 0x3400...0x4DBF, 0x4E00...0x9FFF, 0xF900...0xFAFF: return true
    default: return false
    }
}

/// 文字里汉字的个数。
func hanCount(_ text: String) -> Int {
    text.unicodeScalars.filter(isHan).count
}

/// 方框、横竖线一类的汉字：图标（菜单、复选框、日历、进度条）最常被读成这些。（日、目、田不在内：日历、项目、目录里都有。）
let boxLikeHan: Set<Character> = Set("口回囗囚㗊凹凸三二一十丨")

/// 判断「词」时用的方框字：去掉「回」——返回、回复、回收站里的回是真字；`回回回` 这种读歪的串靠「不同的字」那条挡。
let boxLikeInWords: Set<Character> = boxLikeHan.subtracting(["回"])

/// 这一串汉字是不是整个都由方框、横竖线字组成（`口口口`、`回回回`、`三三`）：那是图标，不是文字。
func isAllBoxLike(_ text: String) -> Bool {
    let han = text.unicodeScalars.filter(isHan)
    return !han.isEmpty && han.allSatisfy { boxLikeHan.contains(Character($0)) }
}

enum WordTokenizer {
    /// 系统的中文分词；只在很短的选区里才会用到，所以放在静态属性里，第一次用才创建（英文图根本碰不到）
    static let shared: NLTokenizer = {
        let tokenizer = NLTokenizer(unit: .word)
        tokenizer.setLanguage(.simplifiedChinese)
        return tokenizer
    }()
}

/// 真词要盖住那一串汉字的多少（严格大于）。星级读成的 `众众公众` 里碰巧有个 `公众`，只盖住一半，不算；
/// 真菜单项 `首页`、`搜索`、`联系人员` 是 100%，`设置与偏好` 是 80%。
let realWordCoverage = 0.5

/// 苹果中文分词器常拆成单字的常见两字界面词（仅作 `hasRealWord` 补充，避免小选区带图标 0.3 置信度时漏认）。
let commonShortUiWords: Set<String> = [
    "我的", "已选", "更多", "账单", "设置", "取消", "删除", "确认", "确定",
    "完成", "保存", "关闭", "打开", "返回", "搜索", "复制", "粘贴", "刷新",
    "新建", "登录", "退出", "帮助", "关于", "一般", "通用", "隐私", "通知",
    "历史", "排行",
]

/// 单字星级/图标形近汉字（防止单字高置信度兜底把图标误当成中文）。
let starLookalikeHan: Set<Character> = Set("大實責实责众次")

/// 文字里有没有「真词」：某一段连续汉字（≥ 2 个）被系统的中文分词切出了词——由 ≥ 2 个不同的字组成、不是主要由方框字组成——
/// 并且这些词盖住了这一段的一半以上。
/// 图标读成的汉字也会碰巧连成词（`冰水`、`大火`），但很少：评审员的语料里，英文图上读歪的汉字串约 3% 过得了这一关，真中文 80% 以上；
/// 过不了的真中文多是系统词典里没有的两字词（`已选`、`更多`、`我的`）和换行折断的残片。
func hasRealWord(_ text: String) -> Bool {
    var run = ""
    var runs: [String] = []
    for scalar in text.unicodeScalars {
        if isHan(scalar) {
            run.unicodeScalars.append(scalar)
        } else {
            if run.count >= 2 { runs.append(run) }
            run = ""
        }
    }
    if run.count >= 2 { runs.append(run) }
    let tokenizer = WordTokenizer.shared
    for han in runs {
        if commonShortUiWords.contains(han) { return true }
        tokenizer.string = han
        var covered = 0
        tokenizer.enumerateTokens(in: han.startIndex..<han.endIndex) { range, _ in
            let token = han[range]
            if token.count >= 2, Set(token).count >= 2,
               Double(token.filter { boxLikeInWords.contains($0) }.count) / Double(token.count) < 0.5 {
                covered += token.count
            }
            return true
        }
        if Double(covered) / Double(han.count) > realWordCoverage { return true }
    }
    return false
}

/// 一遍识别里的一行：文字、Vision 给的框（归一化坐标，原点左下；两遍识别用同一套，直接比）、置信度。
struct PassLine: Equatable {
    let text: String
    let box: CGRect
    var confidence: Float = 1
}

/// 比对两遍识别读出的拉丁内容用的键：只留 ASCII 字母数字，转小写，并把识别时常读混的字符并成一类
/// （l、1 → i，0 → o，5 → s）。汉字、符号、空白都不进键。
func latinKey(_ text: String) -> [UInt8] {
    var key: [UInt8] = []
    for scalar in text.precomposedStringWithCompatibilityMapping.unicodeScalars where scalar.isASCII {
        var byte = UInt8(scalar.value)
        if byte >= 0x41 && byte <= 0x5A { byte += 0x20 }  // A–Z → a–z
        guard (byte >= 0x61 && byte <= 0x7A) || (byte >= 0x30 && byte <= 0x39) else { continue }
        switch byte {
        case 0x6C, 0x31: byte = 0x69  // l、1 → i
        case 0x30: byte = 0x6F        // 0 → o
        case 0x35: byte = 0x73        // 5 → s
        default: break
        }
        key.append(byte)
    }
    return key
}

/// 编辑距离（插入、删除、替换各算 1）。
func editDistance(_ a: [UInt8], _ b: [UInt8]) -> Int {
    if a.isEmpty { return b.count }
    if b.isEmpty { return a.count }
    var previous = Array(0...b.count)
    for i in 1...a.count {
        var current = [Int](repeating: 0, count: b.count + 1)
        current[0] = i
        for j in 1...b.count {
            current[j] = min(previous[j - 1] + (a[i - 1] == b[j - 1] ? 0 : 1), previous[j] + 1, current[j - 1] + 1)
        }
        previous = current
    }
    return previous[b.count]
}

/// 中文优先那一遍读出的一行，英文优先那一遍能不能用别的东西解释。
///
/// 英文优先在这一行的位置（框重叠过半）读出的拉丁内容，和这一行去掉汉字之后的拉丁内容一样（编辑距离不超过 20%），
/// 就说明那几个「汉字」是图标、星级被读歪的；英文优先在这个位置什么都没读到、或者读出来对不上，就解释不了。
func isExplainedByEnglishPass(_ line: PassLine, englishFirst: [PassLine]) -> Bool {
    let area = line.box.width * line.box.height
    let overlapping = englishFirst.filter { other in
        let common = line.box.intersection(other.box)
        guard !common.isNull else { return false }
        let smaller = min(area, other.box.width * other.box.height)
        return smaller > 0 && common.width * common.height >= 0.5 * smaller
    }.sorted { $0.box.minX < $1.box.minX }
    guard !overlapping.isEmpty else { return false }
    // 超长的行只比前 400 个字符，编辑距离是平方级的
    let chinese = Array(latinKey(line.text).prefix(400))
    let english = Array(overlapping.flatMap { latinKey($0.text) }.prefix(400))
    // 两边都没有字母：英文优先把那里读成了符号（* • = 之类）——图标、星级。但置信度拉满（1.0）的纯汉字行是真中文：
    // 英文优先有时把整行中文读成符号或西里尔字母（`ВАЛА`、`ЛК#`），不能因此抹掉
    if chinese.isEmpty && english.isEmpty { return line.confidence < 0.99 }
    if chinese.isEmpty || english.isEmpty { return false }
    return editDistance(chinese, english) <= max(1, max(chinese.count, english.count) / 5)
}

/// 很短的选区（识别出的行数不超过这个数）：证据凑不够 6 行，改看有没有「真词」。
let shortSelectionLines = 10

/// 两遍识别的结果里挑一遍用。
///
/// 中文优先那一遍里有「有连续的汉字、并且英文优先那一遍解释不了」的行，就认为图里有真中文，整张图用中文优先那一遍；
/// 否则用英文优先那一遍——不含中文的图，输出和只做英文优先时完全一样。证据分三档：
///  · 强：有一行置信度 ≥ 0.5，一行就够（`取消 确定` 这样很短的选区也认得出来）；
///  · 弱：行行都只有 0.3——图标读歪的汉字几乎都是这档，但夹着表情符号的中文菜单也是（每行都被表情拖到 0.3）。
///    区别在量：图标读歪出来的弱行最多四五行、十几个字，整页的中文有十几行、几十个字，所以弱证据要 ≥ 6 行并且 ≥ 20 个汉字；
///  · 很短的选区（≤ 10 行）：量凑不够——带图标的菜单项（`B 首页`）每行都是 0.3，选一两行是最常见的用法。
///    这时看有没有「真词」（`hasRealWord`：系统的中文分词在那串汉字里切出了词）：有，并且这一行英文优先解释不了、或者置信度 ≥ 0.5，就算数。
///    `Search 搜索` 这种中英混排的一行，英文优先把汉字丢了、剩下的英文两遍一样，所以「解释得了」，要靠置信度 ≥ 0.5 + 真词才认得出。
///
/// 为什么不能只数汉字：图标读成的汉字多半孤零零一个，但星级、成排的图标会读成连着的好几个（`大實女實*`、`實責責次次`），
/// 光看汉字分不开。分得开的是另一遍：图标和星级在英文优先那一遍里读成符号（`*****`），旁边的英文字母两遍读出来一样；
/// 真中文在英文优先那一遍里读成乱码、被丢掉，或者在汉字的位置多出乱码字母，两遍对不上。
/// 只靠置信度也分得开，但置信度的档位（0.3 / 0.5 / 1.0）跟 Vision 的模型版本有关，换一个系统版本就可能失效；
/// 所以置信度只用来给「解释不了」的行分强弱，不单独当判据。
///
/// 已知会判错的：成片的纯图标——一页里有 ≥ 6 行读成了汉字的图标行、≥ 20 个汉字，或者有一行置信度 ≥ 0.5 而英文优先没读到——
/// 会被认成中文：整张图改用中文优先那一遍（英文单词多几处读错、半角括号变全角），图标位置多出几个汉字；
/// 选区只有这么几行时，汉字数还可能压过字母数，翻译方向被带反。评审员的语料里只有「一页塞满方框图标」这一种（96 张里 6 张）。
/// 漏判的：整张图里只有孤立的单个汉字（按钮、标签页上的一个字）；中文优先什么都没读到；系统词典里没有的两字词
/// （`日历`、`项目`、`更多`）加图标、又没有置信度 ≥ 0.5 的行；很长的页面里只夹着一两个中文词；竖排文字——这些仍按老办法读，
/// 中文读不出来，英文页保持原样。
func pickRecognitionChoice<T>(chineseFirst: [T], englishFirst: [T], line: (T) -> PassLine) -> (lines: [T], pickedChinese: Bool) {
    let english = englishFirst.map(line)
    let lines = chineseFirst.map(line)
    let unexplained = lines.filter { hasChineseRun($0.text) && !isAllBoxLike($0.text) && !isExplainedByEnglishPass($0, englishFirst: english) }
    let strong = unexplained.contains { $0.confidence >= 0.5 }
    // 长短混排截屏（如 11 行以上 "Search 搜索"）：即使英文片段能解释掉汉字，高置信度真词仍必须保留，
    // 否则超过 shortSelectionLines 后整张图的汉字会被英文优先遍悄悄丢掉。
    let strongRealWord = lines.contains { candidate in
        hasChineseRun(candidate.text) && hasRealWord(candidate.text) && candidate.confidence >= 0.5
    }
    let weak = unexplained.filter { $0.confidence < 0.5 }
    var foundChinese = strong || strongRealWord || (weak.count >= 6 && weak.reduce(0) { $0 + hanCount($1.text) } >= 20)
    if !foundChinese && lines.count <= shortSelectionLines {
        foundChinese = lines.contains { candidate in
            hasChineseRun(candidate.text) && hasRealWord(candidate.text) && unexplained.contains(candidate)
        }
        // 小选区兜底：英文优先遍未读出任何有效字母（常见于单个汉字按钮「助」「关」或带空格/数字隔开的「第 1 步」「共 3 项」），
        // 且中文优先遍给出了高置信度单字或 ≥2 个非方框汉字时，不能把真中文丢成空数组。
        if !foundChinese {
            let englishHasLetters = english.contains { line in
                line.text.unicodeScalars.contains { scalar in
                    let cat = scalar.properties.generalCategory
                    return cat == .uppercaseLetter || cat == .lowercaseLetter || cat == .titlecaseLetter || cat == .otherLetter
                }
            }
            if !englishHasLetters {
                foundChinese = lines.contains { candidate in
                    guard !isAllBoxLike(candidate.text) else { return false }
                    let hanScalars = Array(candidate.text.unicodeScalars.filter(isHan))
                    guard !hanScalars.isEmpty else { return false }
                    if hanScalars.count == 1 {
                        return candidate.confidence >= 0.99
                            && !starLookalikeHan.contains(Character(hanScalars[0]))
                            && !isExplainedByEnglishPass(candidate, englishFirst: english)
                    }
                    // 多字兜底同样排除星级/方框形近字占多数的伪汉字行（如「實責責次次」「大實責」「众次」「口众」）
                    let lookalikeCount = hanScalars.filter { scalar in
                        let ch = Character(scalar)
                        return starLookalikeHan.contains(ch) || boxLikeInWords.contains(ch)
                    }.count
                    guard lookalikeCount * 2 <= hanScalars.count else { return false }
                    return candidate.confidence >= 0.5
                        && Set(hanScalars).count >= 2
                        && !isExplainedByEnglishPass(candidate, englishFirst: english)
                }
            }
        }
    }
    return foundChinese ? (chineseFirst, true) : (englishFirst, false)
}

func pickRecognition<T>(chineseFirst: [T], englishFirst: [T], line: (T) -> PassLine) -> [T] {
    pickRecognitionChoice(chineseFirst: chineseFirst, englishFirst: englishFirst, line: line).lines
}

/// 两个请求里可能有一个失败（`perform` 会抛出，但另一个请求的结果已经有了）：能用哪一遍就用哪一遍，两遍都没有才算失败（nil）。
/// 同时显式返回是否选中了中文优先遍，避免两遍均为空或碰巧全等时反推失真。
func chooseRecognitionChoice<T>(chineseFirst: [T]?, englishFirst: [T]?, line: (T) -> PassLine) -> (lines: [T], pickedChinese: Bool)? {
    switch (chineseFirst, englishFirst) {
    case let (chinese?, english?): return pickRecognitionChoice(chineseFirst: chinese, englishFirst: english, line: line)
    case let (chinese?, nil): return (chinese, true)
    case let (nil, english?): return (english, false)
    case (nil, nil): return nil
    }
}

func chooseRecognition<T>(chineseFirst: [T]?, englishFirst: [T]?, line: (T) -> PassLine) -> [T]? {
    chooseRecognitionChoice(chineseFirst: chineseFirst, englishFirst: englishFirst, line: line)?.lines
}

// MARK: - 日文、韩文、阿拉伯文、泰文：补第三遍（自动识别语言）

/// 前两遍的语言列表里只有 `en-US`、`zh-Hans`。Vision 以第一个语言为主（列表里后面的语言完全不起作用），实测（macOS 26.6，渲染出的界面页）：
///  · 拉丁字母（法、德、西、葡、意、荷、波、土、印尼、越南）和西里尔字母（俄、乌克兰）英文优先那遍就读得出来，
///    与「该语言优先」那遍逐行相同，不用补；
///  · 日文假名、韩文、阿拉伯文、泰文英文优先、中文优先都读成乱码或丢掉（字符错误率 90% 以上）；
///    只有把该语言放在第一位、或者打开 `automaticallyDetectsLanguage` 才读得出来，两种办法的结果几乎一样，
///    后者不用先知道是哪种语言，一遍就覆盖所有这几种，所以补的这一遍用它；
///  · 希伯来文、印地文、希腊文 Vision 根本不支持（`supportedRecognitionLanguages` 里没有），哪种设置都读不出来。
/// 补这一遍要多花一遍的时间（真外文页上比前两遍合起来还贵），所以只在「前两遍没把图里的字读明白」时才补，见 `shouldTryAutomaticLanguage`；
/// 补完之后只有读出了「真的」日文假名、韩文、阿拉伯文、泰文才改用它，见 `hasForeignText`——否则一切照旧，输出与补这一遍之前完全一样。
/// 补这一遍有两道保险，见 `canAffordAutomaticPass`、`automaticPassDeadlineSeconds`：前两遍用了很久就不补；补的时候超过期限就放弃，保住前两遍的结果。
enum ForeignScript {
    case kana, hangul, arabic, thai
}

/// 一个字符在「外文证据」里的角色。
enum ForeignGlyph: Equatable {
    /// 字母：算进「连着几个」
    case letter(ForeignScript)
    /// 附在字母上的记号：片假名的长音符 `ー`、假名的浊点、阿拉伯文的延长符 `ـ` 和元音符号、泰文的声调与元音符号。
    /// 夹在一段字母之中时这一段接着算，但自己不算个数——图标、笔画被读歪时最常冒出这些
    case joiner(ForeignScript)
}

/// 这个字符在这几种文字里是字母、附在字母上的记号，还是都不是（标点、数字、符号、没有分配的码位、别的文字）。
/// 先按区块认文字，再按 Unicode 的 general category 分字母和记号——表现形式区里的括号、货币符号、宗教套语符号都不是字母。
/// 谚文兼容字母（`ㅡ` `ㅣ` `ㅁ` `ㅇ`……长得和横线、竖线、方框、圆圈一样）不认：真韩文里只有 `ㅋㅋ` 这样的网络用语才用到。
func foreignGlyph(of scalar: Unicode.Scalar) -> ForeignGlyph? {
    let script: ForeignScript
    switch scalar.value {
    case 0x3041...0x30FF, 0x31F0...0x31FF, 0xFF66...0xFF9F: script = .kana
    case 0x1100...0x11FF, 0xAC00...0xD7A3: script = .hangul
    case 0x0600...0x06FF, 0x0750...0x077F, 0x08A0...0x08FF, 0xFB50...0xFDFF, 0xFE70...0xFEFF: script = .arabic
    case 0x0E00...0x0E7F: script = .thai
    default: return nil
    }
    switch scalar.properties.generalCategory {
    case .otherLetter: return .letter(script)
    case .modifierLetter, .nonspacingMark, .spacingMark, .enclosingMark: return .joiner(script)
    default: return nil
    }
}

/// 一行文字里同一种文字紧挨着连续出现的字母：最长一段的字母数、其中除假名以外的最长一段的字母数，
/// 和字母数 ≥ 2 的段的个数（单个字母不算段）。字母数按**不同的字母**算：`うううううううううううううううう` 是 1 个，
/// 小字、图标、噪点被读成一长串同一个假名（或 `ههههه`）并不是在读字，真词里的字母不会这么重复。
/// 空格、标点、数字、换了另一种文字都会打断「连续」；附在字母上的记号（见 `ForeignGlyph.joiner`）接着算这一段，但自己不算个数，
/// 单独出现（没有字母在前）不起头。
struct ForeignRuns: Equatable {
    var longest = 0
    var longestOutsideKana = 0
    var segments = 0
}

func foreignRuns(_ text: String) -> ForeignRuns {
    var result = ForeignRuns()
    var letters = Set<Unicode.Scalar>()
    var current: ForeignScript?
    func endRun() {
        if letters.count >= 2 { result.segments += 1 }
        letters = []
        current = nil
    }
    for scalar in text.unicodeScalars {
        switch foreignGlyph(of: scalar) {
        case .letter(let script)?:
            if script != current { endRun() }
            current = script
            letters.insert(scalar)
            result.longest = max(result.longest, letters.count)
            if script != .kana { result.longestOutsideKana = max(result.longestOutsideKana, letters.count) }
        case .joiner(let script)? where script == current:
            break
        default:
            endRun()
        }
    }
    endRun()
    return result
}

/// 长得和片假名一模一样的汉字（第三遍把中文读成片假名时，读出来的几乎都是这几个）。键是假名，值是它的汉字形近字。
let kanaLookalikes: [Unicode.Scalar: Unicode.Scalar] = [
    "カ": "力", "オ": "才", "ハ": "八", "ロ": "口", "エ": "工", "タ": "夕", "ト": "卜",
    "ニ": "二", "チ": "千", "ル": "儿", "ミ": "三", "ナ": "十", "ー": "一",
]

/// 第三遍读出的一行假名，能不能用中文优先那遍解释：中文优先在同一位置（框重叠过半）读出了汉字，
/// 而这一行里的每个假名都是其中某个汉字的形近字、每个汉字都在其中——`才一` 读成 `オー`、`力一八一` 读成 `カーハー` 都是这样。
/// 解释得了，这一行就是把中文读歪了，不能当「真的日文」。中文优先在这个位置什么也没读到、或者读出来对不上，就解释不了。
func isExplainedByChinese(_ line: PassLine, chineseFirst: [PassLine]) -> Bool {
    let area = Double(line.box.width * line.box.height)
    guard area > 0 else { return false }
    var han = Set<Unicode.Scalar>()
    for other in chineseFirst {
        let common = line.box.intersection(other.box)
        guard !common.isNull, Double(common.width * common.height) >= 0.5 * area else { continue }
        han.formUnion(other.text.unicodeScalars.filter(isHan))
    }
    var kana = 0
    for scalar in line.text.unicodeScalars {
        switch foreignGlyph(of: scalar) {
        case .letter(.kana)?, .joiner(.kana)?:
            kana += 1
            guard let partner = kanaLookalikes[scalar], han.contains(partner) else { return false }
        case nil:
            if isHan(scalar), !han.contains(scalar) { return false }
        default:
            return false
        }
    }
    return kana > 0
}

/// 中文优先那遍在同一位置（框重叠过半）读出的汉字个数。很小的图里放宽的那条用它：谚文、阿拉伯文、泰文的字母不比同一位置的汉字多，
/// 多半是把中文读歪了（`品吕回` 读成 `마음 미`），不是外文。
func chineseHanCount(at box: CGRect, chineseFirst: [PassLine]) -> Int {
    let area = Double(box.width * box.height)
    guard area > 0 else { return 0 }
    var count = 0
    for other in chineseFirst where other.confidence >= 0.5 {
        let common = box.intersection(other.box)
        guard !common.isNull, Double(common.width * common.height) >= 0.5 * area else { continue }
        count += other.text.unicodeScalars.filter(isHan).count
    }
    return count
}

/// 英文优先那遍在同一位置读出的纯拉丁字母串（不夹数字、标点、空格），字母数与 `count` 相差不超过 1：
/// 泰文的 `ท` `น` `พ` 和拉丁小写 `n` `u` `w` 几乎同形，`nu` 会被第三遍读成 `ทน`；英文优先读得对时是纯字母串。
func englishReadsPlainLetters(at box: CGRect, count: Int, englishFirst: [PassLine]) -> Bool {
    let area = Double(box.width * box.height)
    guard area > 0 else { return false }
    for other in englishFirst where other.confidence >= 0.5 {
        let common = box.intersection(other.box)
        guard !common.isNull, Double(common.width * common.height) >= 0.5 * area else { continue }
        let scalars = Array(other.text.unicodeScalars)
        if !scalars.isEmpty, scalars.allSatisfy({ ($0.value >= 0x41 && $0.value <= 0x5A) || ($0.value >= 0x61 && $0.value <= 0x7A) }), abs(scalars.count - count) <= 1 { return true }
    }
    return false
}

/// 太小的框（像素高度）不是能读的字：Retina 图上正文高 16 像素以上，1 倍图上 8 像素以上。
let minForeignLineHeight = 7.0

/// 一行文字里的字母：假名、谚文、阿拉伯文、泰文的（`foreign`），汉字的（`han`），其余的（拉丁、西里尔……，`other`）。附在字母上的记号、标点、数字都不算。
struct LetterCounts: Equatable {
    var foreign = 0
    var han = 0
    var other = 0
    var all: Int { foreign + han + other }
}

func letterCounts(_ text: String) -> LetterCounts {
    var counts = LetterCounts()
    for scalar in text.unicodeScalars {
        switch foreignGlyph(of: scalar) {
        case .letter?: counts.foreign += 1
        case .joiner?: break
        case nil:
            if isHan(scalar) { counts.han += 1; continue }
            switch scalar.properties.generalCategory {
            case .uppercaseLetter, .lowercaseLetter, .titlecaseLetter, .modifierLetter, .otherLetter: counts.other += 1
            default: break
            }
        }
    }
    return counts
}

/// 这一行里外文字母不少于其它字母（拉丁、西里尔……；汉字不算：日文、韩文里的汉字很常见）。
/// 选区把上一行切了一半，Vision 把剩下的半截读成一行拉丁乱码，碰巧夹着 3 个泰文字母（`uan Supe oi6 เมา m kba`）——这不是泰文。
func isCoherentForeignLine(_ text: String) -> Bool {
    let counts = letterCounts(text)
    return counts.foreign >= counts.other
}

/// 第三遍的结果里有没有「真的」日文、韩文、阿拉伯文、泰文——有，整张图才改用第三遍。
///
/// 图标、符号被读歪时英文页和中文页里也会冒出个别假名、谚文、阿拉伯字母（`う`、`스`、`ー`、`นรนท์`），多半是 1–2 个字、置信度 0.3–0.5；
/// 把中文读成片假名更常见：有十几个汉字长得和片假名一模一样（`力` `カ`、`才` `オ`、`一` `ー`），很短的中文选区（`才一`）会被读成置信度 1.0 的 `オー`。
/// 真正读出来的整词不是这样，所以要求（只看置信度 ≥ 0.5、框高 ≥ 7 像素、并且外文字母不少于其它字母（`isCoherentForeignLine`）的行；个数只数字母，见 `foreignRuns`）：
///  · 有一行连着 ≥ 3 个同一种文字的不同字母，或者
///  · 有一行连着 ≥ 2 个、并且置信度 ≥ 0.99（`설정`、`ホーム`：很短的选区，一个词就两三个字，置信度是满的），或者
///  · 图很小（`tiny`）时，韩文、阿拉伯文、泰文有一行连着 ≥ 2 个、置信度 ≥ 0.5：很短的选区里一个词就两个字，第三遍给的置信度多半只有 0.5。
///    假名不放宽，长得像片假名的汉字最容易在这里冒出来；并且整张图里（置信度 ≥ 0.5 的行）这几种文字的字母要占一半以上——
///    一行中文里夹着两个被读成谚文的杂点（`1102mm래퍼`）不是韩文，或者
///  · 至少有两段（每段连着 ≥ 2 个字母，可以在不同的行里）。
/// 含假名的行如果能用中文优先那遍解释（`isExplainedByChinese`），那是把中文读歪了，这一行不算证据。
func hasForeignText(_ lines: [PassLine], imageHeight: Double, tiny: Bool = false, chineseFirst: [PassLine] = [], englishFirst: [PassLine] = []) -> Bool {
    let readable = lines.filter { $0.confidence >= 0.5 && Double($0.box.height) * imageHeight >= minForeignLineHeight }
    var segments = 0
    for line in readable {
        let runs = foreignRuns(line.text)
        guard runs.longest >= 1, isCoherentForeignLine(line.text), !isExplainedByChinese(line, chineseFirst: chineseFirst) else { continue }
        if runs.longest >= 3 || (runs.longest >= 2 && line.confidence >= 0.99) { return true }
        if tiny, runs.longestOutsideKana >= 2, foreignDominates(readable),
           chineseHanCount(at: line.box, chineseFirst: chineseFirst) < letterCounts(line.text).foreign,
           !englishReadsPlainLetters(at: line.box, count: letterCounts(line.text).foreign, englishFirst: englishFirst) { return true }
        segments += runs.segments
    }
    return segments >= 2
}

/// 这些行里假名、谚文、阿拉伯文、泰文的字母占所有字母的一半以上。
func foreignDominates(_ lines: [PassLine]) -> Bool {
    var foreign = 0, all = 0
    for line in lines {
        let counts = letterCounts(line.text)
        foreign += counts.foreign
        all += counts.all
    }
    return foreign * 2 >= all
}

/// 补第三遍是锦上添花，不能把已经读出来的结果搭进去（Rust 那边一到 60 秒就杀掉整个辅助程序，前两遍的结果也跟着丢了）：
///  · 前两遍已经用了这么久（慢机器、超大的图），第三遍比它们合起来还贵，就不补了；
///  · 补的时候，到辅助程序启动后这么久还没出结果就放弃（那个线程留在后台，进程退出时一起结束），保留前两遍的结果。
let automaticPassFirstPassLimitSeconds = 15.0
let automaticPassDeadlineSeconds = 40.0
func canAffordAutomaticPass(firstPassSeconds: Double) -> Bool {
    firstPassSeconds < automaticPassFirstPassLimitSeconds
}

/// 在后台线程里跑 `work`，最多等 `seconds` 秒。返回是不是在期限内跑完了；超时的话线程留在后台。
func finishesWithin(_ seconds: Double, _ work: @escaping () -> Void) -> Bool {
    let finished = DispatchSemaphore(value: 0)
    DispatchQueue.global(qos: .userInitiated).async {
        work()
        finished.signal()
    }
    return finished.wait(timeout: .now() + max(0, seconds)) == .success
}

/// 检测到的文字区域（归一化坐标）里，被置信度 ≥ `minConfidence` 的行盖住的面积比例。没有检测到文字区域返回 nil。
func textCoverage(rects: [CGRect], lines: [PassLine], minConfidence: Float) -> Double? {
    var total = 0.0, covered = 0.0
    for rect in rects {
        let area = Double(rect.width * rect.height)
        guard area > 0 else { continue }
        total += area
        var common = 0.0
        for line in lines where line.confidence >= minConfidence {
            let overlap = rect.intersection(line.box)
            if !overlap.isNull { common += Double(overlap.width * overlap.height) }
        }
        covered += min(area, common)
    }
    return total > 0 ? covered / total : nil
}

/// 文字区域被读出来的比例低于这个，就认为图里有前两遍没读明白的字。
/// 实测（渲染出的界面页）：拉丁语系、西里尔字母、英文、中文的页面这个比例几乎都在 0.9 以上，
/// 日、韩、阿拉伯、泰文的页面多数在 0.5 以下。
let textCoverageFloor = 0.8
/// 算比例时认置信度不低于这个的行。读歪的乱码多半只有 0.3–0.5，算进去就会把读不出来的文字当成「读出来了」；
/// 但带图标、表情的中文菜单、很小的字本来就常常只有 0.3–0.5，大图里这样的行很多，全不认的话会白补很多遍。
/// 所以只在不大的图里（补一遍不太贵）认 0.5，大图里放宽到 0.3——大图里的外文页文字很多，覆盖比例本来就低得明显；
/// 放宽带来的漏网（置信度 0.3 的整页乱码也算「盖住了」）由 `lowConfidenceShare` 兜底。
let strictCoverageConfidence: Float = 0.5
let relaxedCoverageConfidence: Float = 0.3
let strictCoverageMaxMegapixels = 2.5
/// 检测器没找到文字区域时，前两遍读出来的行里最高的置信度低于这个，也算没读明白。
let lowConfidenceCeiling: Float = 0.7
/// 很小的选区（一个按钮、一个词，约 500×500 像素以内）：补一遍只要几十到一百多毫秒，而前两遍的信号在这里最不可靠——
/// 检测器常常一块区域也找不到；英文优先会把 `ホーム` 读成置信度 1.0 的 `*-4`、把阿拉伯文读成置信度 1.0 的 `15, Lies`，被当成「读明白了」。
/// 所以一律补，靠采信那一关把关。
let tinyImageMaxMegapixels = 0.25
/// 最终用的是英文优先那遍、读出 ≥ 4 行、其中置信度不到 0.5 的占这么多以上，也算没读明白：英文页上的行几乎都是 1.0（偶尔 0.5），
/// 整页外文被它读成乱码时行行都是 0.3。大图里不能只靠「盖住的面积」（0.3 的乱码行也盖得住），一整页阿拉伯文就这样漏过；
/// 也不能让一行读得很好的日期把整页外文挡在门外（「最高置信度 < 0.7」）。
/// 用中文优先那遍时不看这一条：带图标、表情的中文菜单，行行都只有 0.3。
let lowConfidenceShare = 0.6
let lowConfidenceShareMinLines = 4

/// 前两遍有没有把图里的字读明白；没有就补第三遍（自动识别语言）。
/// 补之前不知道图里是什么文字，读不出来的字没法认，所以用「没读明白」当条件：
///  · 很小的选区一律补；
///  · 前两遍都什么也没读到；
///  · 最终用的是英文优先那遍，而它读出的行大多置信度很低；
///  · 文字区域大半没被读出来（不论哪一遍读出来都算：中文页是中文优先那遍读出来的，英文页是英文优先那遍）。
/// 文字区域靠检测器找（`textRects`，要跑一次检测，所以前几种情况已经定了就不调用）。
/// 误触发（图标多、置信度低的真文字）只是多花一遍的时间，结果仍要过 `hasForeignText` 这一关。
func shouldTryAutomaticLanguage(
    chineseFirst: [PassLine]?, englishFirst: [PassLine]?,
    chosen: [PassLine], chosenIsChinese: Bool,
    megapixels: Double, textRects: () -> [CGRect]
) -> Bool {
    if megapixels <= tinyImageMaxMegapixels { return true }
    let lines = (chineseFirst ?? []) + (englishFirst ?? [])
    if lines.isEmpty { return true }
    if !chosenIsChinese, chosen.count >= lowConfidenceShareMinLines,
       Double(chosen.filter { $0.confidence < 0.5 }.count) / Double(chosen.count) >= lowConfidenceShare { return true }
    let rects = textRects()
    if rects.isEmpty { return (lines.map { $0.confidence }.max() ?? 0) < lowConfidenceCeiling }
    let confidence = megapixels <= strictCoverageMaxMegapixels ? strictCoverageConfidence : relaxedCoverageConfidence
    let coverage = [chineseFirst, englishFirst]
        .compactMap { $0 }
        .compactMap { textCoverage(rects: rects, lines: $0, minConfidence: confidence) }
        .max() ?? 0
    return coverage < textCoverageFloor
}

// MARK: - 自检

/// `--selftest`：用合成的图片核对像素分析、用字符串核对语言挑选，不碰 Vision。失败时往 stderr 说清哪一条，退出码非 0。
func runSelfTest() -> Never {
    var failures: [String] = []
    func check(_ condition: Bool, _ message: String) { if !condition { failures.append(message) } }

    // 语言挑选：真中文连着汉字，图标读成的汉字孤零零一个
    for text in ["新建任务", "更多", "◎ 新建任务", "AI 助手 (BETA)", "Esc 关闭覆盖层。", "按 X 开始", "日本語", "㐀㐁"] {
        check(hasChineseRun(text), "语言挑选：「\(text)」是中文，要认出来")
    }
    for text in ["三 Menu", "口 Remember me", "曲 Calendar", "Tasks (0)", "按", "三 口 目", "（BETA）", "© 2026", "", "日 a 本"] {
        check(!hasChineseRun(text), "语言挑选：「\(text)」不算有中文")
    }
    // 语言挑选（二）：两遍识别挑哪一遍。row 是同一个位置，两遍的框一样；图标读歪的汉字置信度多半只有 0.3
    func rect(_ x: Double, _ y: Double, _ width: Double = 0.4) -> CGRect { CGRect(x: x, y: y, width: width, height: 0.04) }
    func pass(_ text: String, _ box: CGRect, _ confidence: Float = 1) -> PassLine { PassLine(text: text, box: box, confidence: confidence) }
    func expectPick(_ name: String, zh: [PassLine], en: [PassLine], chinese: Bool) {
        let chosen = pickRecognition(chineseFirst: zh, englishFirst: en, line: { $0 })
        check(chosen == (chinese ? zh : en), "语言挑选：\(name)——应该用\(chinese ? "中文" : "英文")优先那一遍")
    }
    func rows(_ count: Int, _ text: String, _ confidence: Float) -> [PassLine] { (0..<count).map { pass(text, rect(0.1, 0.08 * Double($0)), confidence) } }
    let row = rect(0.1, 0.8), other = rect(0.1, 0.5)
    // 真中文：英文优先把它读成乱码、丢掉，或者在汉字的位置多出乱码字母
    expectPick("纯中文，英文优先读成乱码", zh: [pass("新建任务", row)], en: [pass("X#5127", row)], chinese: true)
    expectPick("纯中文，英文优先丢掉了", zh: [pass("新建任务", row)], en: [pass("Tasks", other)], chinese: true)
    expectPick("纯中文，英文优先什么都没读到", zh: [pass("更多", row)], en: [], chinese: true)
    expectPick("中英混排，汉字的位置英文优先读成乱码字母",
               zh: [pass("API Key 只存放在 Keychain 里", row, 0.5)], en: [pass("API Key RIXE Keychain #", row)], chinese: true)
    expectPick("图标 + 中文", zh: [pass("◎ 新建任务", row)], en: [pass("+ ST22193", row)], chinese: true)
    // 图标、星级被读成汉字：英文优先在同一位置读出符号，旁边的英文两遍一样
    expectPick("星级 + 英文", zh: [pass("大實女實* Excellent quality,fits perfectly", row, 0.3)],
               en: [pass("***** Excellent quality, fits perfectly", row)], chinese: false)
    expectPick("星级 + 英文，I 和 l 读混", zh: [pass("真責众众公 Not what lexpected", row, 0.3)],
               en: [pass("* * * * * Not what I expected", row)], chinese: false)
    expectPick("星级 + 英文，英文优先把一行拆成两段",
               zh: [pass("大實 Good value for money", row, 0.3)],
               en: [pass("* Good value", rect(0.1, 0.8, 0.2)), pass("for money", rect(0.3, 0.8, 0.2))], chinese: false)
    expectPick("星级 + 英文，英文优先的两段不是按从左到右的顺序给的",
               zh: [pass("大實 Good value for money", row, 0.5)],
               en: [pass("for money", rect(0.3, 0.8, 0.2)), pass("* Good value", rect(0.1, 0.8, 0.2))], chinese: false)
    // 两遍读出的英文允许有一点出入（编辑距离不超过 20%，至少容 1 个字母）；汉字的位置多出一串乱码字母就不行
    expectPick("星级 + 英文，一个字母读错", zh: [pass("大實 Hello world", row, 0.3)], en: [pass("* Helo world", row)], chinese: false)
    expectPick("星级 + 很短的英文，一个字母读错", zh: [pass("真众公众的 Bad", row, 0.3)], en: [pass("* Bd", row)], chinese: false)
    expectPick("星级 + 很短的英文，一个字母读错（置信度 0.5：解释得了与否才决定结果）", zh: [pass("大實女 Bad", row, 0.5)], en: [pass("* Bd", row)], chinese: false)
    expectPick("星级 + 英文，出入超过 20%", zh: [pass("大實 Hello world", row, 0.5)], en: [pass("* Hxxo wxrld", row)], chinese: true)
    expectPick("汉字的位置英文优先读成了字母", zh: [pass("新建任务 Tasks", row)], en: [pass("ST22193 Tasks", row)], chinese: true)
    expectPick("只有星级，英文优先读成符号", zh: [pass("實責責次次", row, 0.3)], en: [pass("*****", row)], chinese: false)
    expectPick("评分条", zh: [pass("4大女女女* 12%", row, 0.3)], en: [pass("4 ***** 12%", row)], chinese: false)
    expectPick("没有连续的汉字", zh: [pass("三 Menu", row), pass("口 Remember me", other)], en: [], chinese: false)
    expectPick("中文优先什么都没读到", zh: [], en: [pass("Tasks", row)], chinese: false)
    // 一行星级 + 一行真中文：只要有一行是真中文，整张图用中文优先那一遍
    expectPick("星级 + 真中文", zh: [pass("大實女實* Excellent", row, 0.3), pass("新建任务", other)],
               en: [pass("***** Excellent", row), pass("X#5127", other)], chinese: true)
    // 已知的局限：只有星级的一行，英文优先把它整个丢了；置信度只有 0.3 时一行不够，要 ≥ 0.5 才会被认成中文
    expectPick("只有星级、英文优先读到的在别处，置信度 0.3", zh: [pass("實責責次次", row, 0.3)], en: [pass("Tasks", other)], chinese: false)
    expectPick("（已知局限）只有星级、英文优先读到的在别处，置信度 0.5", zh: [pass("實責責次次", row, 0.5)], en: [pass("Tasks", other)], chinese: true)
    // 框重叠：过半才算同一行
    expectPick("框重叠 80%：同一行", zh: [pass("大實 Hello", rect(0.1, 0.8), 0.5)], en: [pass("* Hello", rect(0.18, 0.8))], chinese: false)
    expectPick("框重叠 60%：同一行", zh: [pass("大實 Hello", rect(0.1, 0.8), 0.5)], en: [pass("* Hello", rect(0.26, 0.8))], chinese: false)
    expectPick("框只重叠 30%：不是同一行", zh: [pass("大實 Hello", rect(0.1, 0.8), 0.5)], en: [pass("* Hello", rect(0.38, 0.8))], chinese: true)
    expectPick("竖直方向不重叠：不是同一行", zh: [pass("大實 Hello", rect(0.1, 0.8), 0.5)], en: [pass("* Hello", rect(0.1, 0.7))], chinese: true)

    // 置信度拉满（1.0）的纯汉字行是真中文：英文优先有时把整行中文读成符号或西里尔字母，不能因此抹掉
    expectPick("纯汉字、置信度 1.0，英文优先读成西里尔字母", zh: [pass("联系人员", row, 1)], en: [pass("ВАЛА", row)], chinese: true)
    expectPick("纯汉字、置信度 1.0，英文优先读成符号", zh: [pass("联系人员", row, 1)], en: [pass("****", row)], chinese: true)
    expectPick("纯汉字、置信度 0.3，英文优先读成符号（图标、星级）", zh: [pass("實責責次次", row, 0.3)], en: [pass("****", row)], chinese: false)

    // 置信度：强证据（一行 ≥ 0.5）一行就够；弱证据（只有 0.3）要 ≥ 6 行并且 ≥ 20 个汉字。
    // 这几组用读歪的杂音（`實責責次次` 系统词典里切不出真词），别用真中文——真中文在短选区里走另一条路（见下面）
    expectPick("一行 0.5 的短中文（取消 确定）", zh: [pass("取消 确定", row, 0.5)], en: [], chinese: true)
    expectPick("一行 0.3 的读歪的词", zh: [pass("搜案", row, 0.3)], en: [], chinese: false)
    expectPick("几行 0.3 的图标汉字", zh: rows(4, "回回回回", 0.3), en: [], chinese: false)
    expectPick("0.3 的行数不够（5 行，每行 5 字）", zh: rows(5, "實責責次次", 0.3), en: [], chinese: false)
    expectPick("0.3 的字数不够（6 行，每行 3 字 = 18 字）", zh: rows(6, "實責責", 0.3), en: [], chinese: false)
    expectPick("0.3 的行数和字数刚好够（6 行，每行 4 字 = 24 字）", zh: rows(6, "實責責次", 0.3), en: [], chinese: true)
    expectPick("夹着表情符号的中文菜单：整页都是 0.3，但行多字多", zh: rows(8, "设置与偏好", 0.3), en: [pass("*#F*", rect(0.1, 0.95))], chinese: true)
    expectPick("弱证据 + 一行强证据：强的一行就够", zh: rows(2, "實責責次次", 0.3) + [pass("新建任务", rect(0.1, 0.9), 0.5)], en: [], chinese: true)
    expectPick("被英文优先解释掉的行不算证据（即使置信度是 1）", zh: [pass("大實女實* Excellent", row, 1)], en: [pass("***** Excellent", row)], chinese: false)
    expectPick("被解释掉的 0.3 星级行再多也不算（8 行）", zh: rows(8, "實責責次次 Not bad", 0.3), en: rows(8, "***** Not bad", 1), chinese: false)

    // 很短的选区（≤ 10 行）：量凑不够，看有没有「真词」。带图标的菜单项每行都是 0.3，选一两行是最常见的用法
    expectPick("短选区：图标 + 中文，英文优先读成乱码字母", zh: [pass("B 首页", row, 0.3)], en: [pass("ВИЛ", row)], chinese: true)
    expectPick("短选区：只有一行 0.3 的真词", zh: [pass("搜索", row, 0.3)], en: [], chinese: true)
    expectPick("短选区：三行带图标的菜单，都是 0.3", zh: [pass("© 数据分析", rect(0.1, 0.8), 0.3), pass("D 帮助", rect(0.1, 0.7), 0.3), pass("⑦ 联系人", rect(0.1, 0.6), 0.3)],
               en: [pass("•", rect(0.1, 0.8)), pass("• #", rect(0.1, 0.7))], chinese: true)
    expectPick("短选区：中英混排，英文优先把汉字丢了、剩下的英文一样，靠置信度 0.5 + 真词", zh: [pass("Search 搜索", row, 0.5)], en: [pass("Search", row)], chinese: true)
    expectPick("短选区：中英混排，置信度 0.5，英文优先在汉字的位置读出乱码字母", zh: [pass("WorkBuddy 助手", row, 0.5)], en: [pass("WorkBuddy BJ#", row)], chinese: true)
    expectPick("短选区：汉字被英文优先读成符号，置信度 0.5 + 真词", zh: [pass("共享文件", row, 0.5)], en: [pass("****", row)], chinese: true)
    expectPick("（已知局限）短选区：中英混排，置信度只有 0.3、又被英文优先解释掉", zh: [pass("Mac 设置", row, 0.3)], en: [pass("Mac", row)], chinese: false)
    expectPick("（已知局限）短选区：纯汉字 0.3，英文优先读成符号", zh: [pass("账单", row, 0.3)], en: [pass("ЛК#", row)], chinese: false)
    expectPick("短选区：星级读成的汉字，置信度 0.5，被符号解释掉、系统词典里也切不出词", zh: [pass("真责众众公", row, 0.5)], en: [pass("***", row)], chinese: false)
    expectPick("短选区：方框读成的汉字不算词", zh: [pass("回回回", row, 0.3), pass("口众", rect(0.1, 0.7), 0.3)], en: [], chinese: false)
    expectPick("短选区：重复的字不算词（大大、次次）", zh: [pass("大大", row, 0.3), pass("次次", rect(0.1, 0.7), 0.3)], en: [], chinese: false)
    expectPick("短选区的上限：10 行带真词的中英混排", zh: rows(10, "Search 搜索", 0.5), en: rows(10, "Search", 1), chinese: true)
    expectPick("长选区：11 行带真词、置信度 0.5 的中英混排必须保留中文", zh: rows(11, "Search 搜索", 0.5), en: rows(11, "Search", 1), chinese: true)
    expectPick("长选区：11 行 0.3 非真词被英文优先解释掉的星级乱码仍不切中文", zh: rows(11, "實責責次次 Search", 0.3), en: rows(11, "***** Search", 1), chinese: false)

    // 编辑距离容差（20%）、弱证据汉字数的边界（19 / 20）
    expectPick("英文出入刚好 20%（10 个字母错 2 个）：解释得了", zh: [pass("大實 Hello world", row, 0.5)], en: [pass("* Hexlo worxd", row)], chinese: false)
    expectPick("弱证据 6 行、19 个汉字：不够", zh: rows(5, "實責責", 0.3) + [pass("實責責次", rect(0.1, 0.9), 0.3)], en: [], chinese: false)
    expectPick("弱证据 6 行、20 个汉字：刚好够", zh: rows(4, "實責責", 0.3) + [pass("實責責次", rect(0.1, 0.9), 0.3), pass("實責責次", rect(0.1, 0.95), 0.3)], en: [], chinese: true)
    // 整行都是方框字的行不是文字：`▢▢▢ Slots` 里的方框被读成 `口口口`（置信度 0.5），英文优先读成 `000`，不能算强证据
    expectPick("整行方框字，置信度 0.5，英文优先读成数字", zh: [pass("口口口", row, 0.5), pass("Slots", other, 0.5)], en: [pass("000", row), pass("Slots", other)], chinese: false)
    expectPick("整行方框字、置信度 1.0，英文优先读成符号：也不算", zh: [pass("回回回回", row, 1)], en: [pass("****", row)], chinese: false)
    // 置信度 1.0 的例外要在行数多、短选区那档用不上的时候也起作用
    expectPick("11 行纯汉字、置信度 1.0，英文优先读成西里尔字母", zh: rows(11, "联系人员", 1), en: rows(11, "ВАЛА", 1), chinese: true)
    // 星级读成的汉字碰巧含一个词（`公众`），但只盖住那串汉字的一半：不算真词
    expectPick("星级读成 `众众公众`（置信度 0.3，英文优先没读到），碰巧含词 `公众`", zh: [pass("*众众公众 Great！", row, 0.3)], en: [], chinese: false)
    expectPick("星级读成 `真众公众的`（置信度 0.3），碰巧含词 `公众`", zh: [pass("真众公众的 Bad", row, 0.3)], en: [], chinese: false)
    // 小选区单字/隔开中文/常见两字界面词（英文优先未读出字母时必须保留真中文）
    expectPick("小选区：单字按钮「助」置信度 1.0，英文优先为空", zh: [pass("助", row, 1.0)], en: [], chinese: true)
    expectPick("小选区：单字按钮「口」方框字不误判为中文", zh: [pass("口", row, 1.0)], en: [], chinese: false)
    expectPick("小选区：单字星级形近字「實」不误判为中文", zh: [pass("實", row, 1.0)], en: [], chinese: false)
    expectPick("小选区：数字隔开的「第 1 步」置信度 0.5，英文优先为空", zh: [pass("第 1 步", row, 0.5)], en: [], chinese: true)
    expectPick("小选区：常见两字界面词「我的」0.3，英文优先为空", zh: [pass("我的", row, 0.3)], en: [], chinese: true)
    // [R1-P1-1] 小选区非连续汉字兜底同样排除星级/方框形近字占多数的伪汉字行（如「實 責 次」「大 實」「口 众」）
    expectPick("小选区：纯数字 + 0.5 隔开星级伪汉字「實 責 次」不误判为中文", zh: [pass("4.5", row, 1.0), pass("實 責 次", other, 0.5)], en: [pass("4.5", row, 1.0)], chinese: false)
    expectPick("小选区：0.5 隔开星级/方框伪汉字「大 實」「口 众」不误判为中文", zh: [pass("大 實", row, 0.5), pass("口 众", other, 0.5)], en: [], chinese: false)

    // 文字里有没有真词
    for text in ["首页", "搜索", "项目", "日历", "返回", "回复", "设置与偏好", "联系人员", "A 首页", "◎ 项目 ©", "是首页", "公众"] {
        check(hasRealWord(text), "hasRealWord：「\(text)」里有真词")
    }
    for text in ["口众", "大大", "次次", "實責責次次", "回回回", "三 Menu", "Tasks", "", "三二", "真众公众的", "众众公众", "回口"] {
        check(!hasRealWord(text), "hasRealWord：「\(text)」里没有真词")
    }
    check(isAllBoxLike("口口口") && isAllBoxLike("回回") && isAllBoxLike("三 二") && !isAllBoxLike("口众") && !isAllBoxLike("Menu") && !isAllBoxLike(""), "isAllBoxLike：整串都是方框字才算")

    // 一个请求失败（结果是 nil）时用另一遍；两遍都没有才算失败；空数组是「图里没有字」，不是失败
    let oneLine = [pass("Tasks", row)], noLines: [PassLine] = []
    check(chooseRecognition(chineseFirst: nil, englishFirst: oneLine, line: { $0 }) == oneLine, "chooseRecognition：中文优先失败时用英文优先")
    check(chooseRecognition(chineseFirst: [pass("新建任务", row)], englishFirst: nil, line: { $0 }) == [pass("新建任务", row)], "chooseRecognition：英文优先失败时用中文优先")
    check(chooseRecognition(chineseFirst: nil as [PassLine]?, englishFirst: nil, line: { $0 }) == nil, "chooseRecognition：两遍都没有才算失败")
    check(chooseRecognition(chineseFirst: noLines, englishFirst: noLines, line: { $0 }) == noLines, "chooseRecognition：两遍都跑完了、图里没有字，不是失败")
    check(chooseRecognition(chineseFirst: noLines, englishFirst: oneLine, line: { $0 }) == oneLine, "chooseRecognition：都跑完了就照常挑")

    // 拉丁内容的键与编辑距离
    check(latinKey("Al") == latinKey("AI"), "latinKey：Al 与 AI 要并成同一个键")
    check(latinKey("l1|!0 5") == Array("iios".utf8), "latinKey：l1 → ii、0 → o、5 → s，符号和空白不进键，实际 \(latinKey("l1|!0 5"))")
    check(latinKey("新建 Tasks（0）") == latinKey("TASKS O"), "latinKey：汉字不进键，全角括号不进键")
    check(latinKey("ＡＢＣ１２") == latinKey("abci2"), "latinKey：全角字母数字先转成半角")
    check(latinKey("").isEmpty && latinKey("三 口").isEmpty, "latinKey：没有字母数字时是空的")
    check(editDistance(Array("kitten".utf8), Array("sitting".utf8)) == 3, "editDistance：kitten → sitting 是 3")
    check(editDistance([], Array("abc".utf8)) == 3 && editDistance(Array("abc".utf8), []) == 3, "editDistance：与空串的距离是长度")
    check(editDistance(Array("abc".utf8), Array("abc".utf8)) == 0, "editDistance：相同的串是 0")

    func near(_ a: (Int, Int, Int)?, _ b: (Int, Int, Int), _ tolerance: Int = 3) -> Bool {
        guard let a = a else { return false }
        return abs(a.0 - b.0) <= tolerance && abs(a.1 - b.1) <= tolerance && abs(a.2 - b.2) <= tolerance
    }

    /// 画一张 sRGB 的合成图：底色 + 若干实心矩形（CoreGraphics 的 y 轴朝上，这里换成朝下的坐标）
    func makeImage(width: Int, height: Int, bg: (Int, Int, Int), rects: [(PixelRect, (Int, Int, Int))]) -> Raster? {
        guard let space = CGColorSpace(name: CGColorSpace.sRGB),
              let context = CGContext(
                data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0, space: space,
                bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue
              ) else { return nil }
        func fill(_ rect: CGRect, _ c: (Int, Int, Int)) {
            context.setFillColor(red: CGFloat(c.0) / 255, green: CGFloat(c.1) / 255, blue: CGFloat(c.2) / 255, alpha: 1)
            context.fill(rect)
        }
        fill(CGRect(x: 0, y: 0, width: width, height: height), bg)
        for (rect, color) in rects {
            fill(CGRect(x: rect.x, y: height - rect.bottom, width: rect.w, height: rect.h), color)
        }
        guard let image = context.makeImage() else { return nil }
        return Raster(cgImage: image)
    }

    // 1. 深色底、浅色字：底色、字色、紧包围盒、右边的空白；同时核对「第 0 行在最上面」
    if let raster = makeImage(width: 200, height: 60, bg: (30, 30, 30), rects: [
        (PixelRect(x: 50, y: 20, w: 40, h: 8), (200, 200, 200)),
    ]) {
        check(raster.rgb(60, 22) == (200, 200, 200), "行序反了：(60,22) 应是笔画色，实际 \(raster.rgb(60, 22))")
        check(raster.rgb(60, 50) == (30, 30, 30), "(60,50) 应是底色，实际 \(raster.rgb(60, 50))")
        let style = analyzeLine(raster, box: PixelRect(x: 46, y: 16, w: 48, h: 16))
        check(near(style?.bg, (30, 30, 30)), "深色底：底色 \(String(describing: style?.bg))")
        check(near(style?.fg, (200, 200, 200)), "深色底：字色 \(String(describing: style?.fg))")
        check(style?.ink?.x == 50 && style?.ink?.y == 20 && style?.ink?.w == 40 && style?.ink?.h == 8,
              "深色底：紧包围盒 \(String(describing: style?.ink))")
        check(style?.room == 110, "右边一直空到图边：room 应为 110，实际 \(String(describing: style?.room))")
        check(style?.roomLeft == 50, "左边一直空到图边：roomLeft 应为 50（笔画从 x=50 起），实际 \(String(describing: style?.roomLeft))")
        // 框高 16 → 外扩 2 像素，四周都是底色，扩满
        check(style?.cover?.x == 48 && style?.cover?.y == 18 && style?.cover?.w == 44 && style?.cover?.h == 12,
              "遮盖范围应是笔画外扩 2 像素：(48,18,44,12)，实际 \(String(describing: style?.cover))")
    } else { check(false, "合成图 1 画不出来") }

    // 2. 右边有别的东西：空白宽度停在它前面
    if let raster = makeImage(width: 200, height: 60, bg: (30, 30, 30), rects: [
        (PixelRect(x: 50, y: 20, w: 40, h: 8), (200, 200, 200)),
        (PixelRect(x: 150, y: 18, w: 10, h: 12), (90, 140, 255)),
    ]) {
        let style = analyzeLine(raster, box: PixelRect(x: 46, y: 16, w: 48, h: 16))
        check(style?.room == 60, "右边 150 处有别的东西：room 应为 60，实际 \(String(describing: style?.room))")
        check(style?.roomLeft == 50, "左边什么也没有：roomLeft 应为 50，实际 \(String(describing: style?.roomLeft))")
    } else { check(false, "合成图 2 画不出来") }

    // 2b. 左边有别的东西：左边的空白停在它后面（从右往左的文字顶着右边，空白在左）
    if let raster = makeImage(width: 200, height: 60, bg: (30, 30, 30), rects: [
        (PixelRect(x: 110, y: 20, w: 60, h: 8), (200, 200, 200)),
        (PixelRect(x: 20, y: 18, w: 10, h: 12), (90, 140, 255)),     // 左边 x 20..<30 有个图标
    ]) {
        let style = analyzeLine(raster, box: PixelRect(x: 106, y: 16, w: 68, h: 16))
        check(style?.ink?.x == 110 && style?.ink?.right == 170, "2b：笔画 x 110..<170，实际 \(String(describing: style?.ink))")
        check(style?.roomLeft == 80, "左边 20..<30 处有图标：roomLeft 应为 110 − 30 = 80，实际 \(String(describing: style?.roomLeft))")
        check(style?.room == 30, "右边一直空到图边（170..<200）：room 应为 30，实际 \(String(describing: style?.room))")
    } else { check(false, "合成图 2b 画不出来") }
    // 2c. 笔画贴着图的左边：左边没有空白
    if let raster = makeImage(width: 200, height: 60, bg: (30, 30, 30), rects: [
        (PixelRect(x: 0, y: 20, w: 40, h: 8), (200, 200, 200)),
    ]) {
        let style = analyzeLine(raster, box: PixelRect(x: 0, y: 16, w: 44, h: 16))
        check(style?.roomLeft == 0, "笔画顶着图的左边：roomLeft 应为 0，实际 \(String(describing: style?.roomLeft))")
    } else { check(false, "合成图 2c 画不出来") }
    // 2d. 左边有一条贯穿的竖分隔线（侧栏与正文之间）：左边的空白停在它后面，从右往左的译文不能越过它延伸
    if let raster = makeImage(width: 200, height: 60, bg: (30, 30, 30), rects: [
        (PixelRect(x: 110, y: 20, w: 60, h: 8), (200, 200, 200)),
        (PixelRect(x: 40, y: 0, w: 1, h: 60), (90, 90, 90)),
    ]) {
        let style = analyzeLine(raster, box: PixelRect(x: 106, y: 16, w: 68, h: 16))
        check(style?.roomLeft == 69, "左边 x=40 有竖线：roomLeft 应为 110 − 41 = 69，实际 \(String(describing: style?.roomLeft))")
    } else { check(false, "合成图 2d 画不出来") }

    // 3. 笔画越出 Vision 框：往外长到空列为止，但最多长「行高的 1/8」（这里框高 16 → 2 像素）
    if let raster = makeImage(width: 200, height: 60, bg: (30, 30, 30), rects: [
        (PixelRect(x: 50, y: 20, w: 40, h: 8), (200, 200, 200)),
    ]) {
        let slight = analyzeLine(raster, box: PixelRect(x: 46, y: 16, w: 36, h: 16)) // 框到 82，笔画到 90
        check(slight?.ink?.right == 84, "越出 8 像素：只长封顶的 2 像素，右边界应是 84，实际 \(String(describing: slight?.ink))")
        let flush = analyzeLine(raster, box: PixelRect(x: 46, y: 16, w: 42, h: 16)) // 框到 88，笔画到 90：漏了 2 像素
        check(flush?.ink?.right == 90, "漏 2 像素：应长到笔画末端 90，实际 \(String(describing: flush?.ink))")
    } else { check(false, "合成图 3 画不出来") }

    // 3a. 文字被隔壁的色块截断（Vision 的框伸进了色块里）：色块的边是「整列都是」，不是笔画，
    //     包围盒只能到文字的末端；不然遮盖块会把隔壁的色块盖掉一截
    if let raster = makeImage(width: 200, height: 60, bg: (255, 255, 255), rects: [
        (PixelRect(x: 20, y: 22, w: 40, h: 8), (34, 34, 34)),         // 文字：x 20..<60
        (PixelRect(x: 64, y: 0, w: 136, h: 60), (45, 95, 209)),       // 右边的蓝色面板：从 x=64 到图边，整列都是
    ]) {
        let style = analyzeLine(raster, box: PixelRect(x: 16, y: 18, w: 60, h: 16)) // 框右边伸到 76，进了面板 12 像素
        check(style?.ink?.x == 20 && style?.ink?.right == 60, "色块不是笔画：包围盒应是 x 20..<60，实际 \(String(describing: style?.ink))")
        check(style?.room == 4, "文字右边到色块只隔 4 像素：room 应为 4，实际 \(String(describing: style?.room))")
        check(near(style?.bg, (255, 255, 255)), "底色仍是白的，不是色块的蓝：\(String(describing: style?.bg))")
        // 文字右边只有 4 像素底色、外扩上限 2：扩 2；左右上下各自按自己的空白扩
        check(style?.cover?.right == 62, "遮盖范围右边只能扩到 62，实际 \(String(describing: style?.cover))")
    } else { check(false, "合成图 3a 画不出来") }

    // 3a'. 色块紧贴着文字（中间一个像素的缝都没有）：遮盖范围一点都不能往那一侧扩
    if let raster = makeImage(width: 200, height: 60, bg: (255, 255, 255), rects: [
        (PixelRect(x: 20, y: 22, w: 40, h: 8), (34, 34, 34)),
        (PixelRect(x: 60, y: 0, w: 140, h: 60), (45, 95, 209)),
    ]) {
        let style = analyzeLine(raster, box: PixelRect(x: 16, y: 18, w: 60, h: 16))
        check(style?.ink?.right == 60 && style?.cover?.right == 60,
              "色块紧贴着：遮盖范围右边就是 60，实际 ink=\(String(describing: style?.ink)) cover=\(String(describing: style?.cover))")
        check(style?.cover?.x == 18, "左边是白底，照常外扩 2：18，实际 \(String(describing: style?.cover))")
    } else { check(false, "合成图 3a' 画不出来") }

    // 3a''. 色块紧贴在文字的左边（Vision 的框伸进了色块）：左边同样不能扩，包围盒也不能把色块的列算进来
    if let raster = makeImage(width: 200, height: 60, bg: (255, 255, 255), rects: [
        (PixelRect(x: 0, y: 0, w: 20, h: 60), (45, 95, 209)),
        (PixelRect(x: 20, y: 22, w: 40, h: 8), (34, 34, 34)),
    ]) {
        let style = analyzeLine(raster, box: PixelRect(x: 16, y: 18, w: 60, h: 16))
        check(style?.ink?.x == 20 && style?.cover?.x == 20,
              "左边紧贴色块：包围盒和遮盖范围的左边都是 20，实际 ink=\(String(describing: style?.ink)) cover=\(String(describing: style?.cover))")
        check(style?.cover?.right == 62, "右边是白底：照常扩 2，实际 \(String(describing: style?.cover))")
    } else { check(false, "合成图 3a'' 画不出来") }

    // 3e. 紧框里的高竖笔（M、l、b 的竖）占了框高的 9 成多，但不是分隔线：框上下总还留着至少一行空边。
    //     这样的列要算进包围盒，不然笔画顶上那一行会漏在遮盖范围外面（真机上 13px 的 More 就漏过）
    if let raster = makeImage(width: 200, height: 60, bg: (30, 30, 30), rects: [
        (PixelRect(x: 20, y: 11, w: 2, h: 11), (220, 220, 220)),   // 竖笔：11 行，框 12 行（y 10..<22），占 92%
        (PixelRect(x: 26, y: 15, w: 10, h: 7), (220, 220, 220)),   // 旁边矮一点的字
    ]) {
        let style = analyzeLine(raster, box: PixelRect(x: 18, y: 10, w: 20, h: 12))
        check(style?.ink?.y == 11 && style?.ink?.x == 20,
              "占框高 92% 的竖笔不是分隔线：包围盒应含它，起点 (20,11)，实际 \(String(describing: style?.ink))")
    } else { check(false, "合成图 3e 画不出来") }

    // 3b. 紧挨着的别的东西（边线）不能被当成这一行的笔画长进来
    if let raster = makeImage(width: 200, height: 60, bg: (30, 30, 30), rects: [
        (PixelRect(x: 50, y: 20, w: 40, h: 8), (200, 200, 200)),
        (PixelRect(x: 96, y: 0, w: 1, h: 60), (90, 90, 90)),   // 竖直的分隔线，离笔画 6 像素
        (PixelRect(x: 0, y: 36, w: 200, h: 1), (90, 90, 90)),  // 水平的分隔线，离笔画 8 像素
    ]) {
        let style = analyzeLine(raster, box: PixelRect(x: 46, y: 16, w: 48, h: 16))
        check(style?.ink?.right == 90 && style?.ink?.bottom == 28,
              "分隔线不该长进来：笔画应是 x 50..<90、y 20..<28，实际 \(String(describing: style?.ink))")
        check(style?.room == 6, "右边 6 像素外是分隔线：room 应为 6，实际 \(String(describing: style?.room))")
    } else { check(false, "合成图 3b 画不出来") }

    // 3d. 紧贴着框底的整行横线（表格线、下划线）：往外长时要挡住，不能当成这一行文字的一部分
    if let raster = makeImage(width: 200, height: 60, bg: (30, 30, 30), rects: [
        (PixelRect(x: 50, y: 20, w: 40, h: 8), (200, 200, 200)),
        (PixelRect(x: 0, y: 30, w: 200, h: 1), (110, 110, 110)),   // 框 y 16..<30，线紧挨着在 y=30
    ]) {
        let style = analyzeLine(raster, box: PixelRect(x: 46, y: 16, w: 48, h: 14))
        check(style?.ink?.bottom == 28, "紧贴着的横线不该长进来：笔画应到 y=28，实际 \(String(describing: style?.ink))")
    } else { check(false, "合成图 3d 画不出来") }

    // 3c. 纯色底的底色要精确（白底不能算成 254）
    if let raster = makeImage(width: 200, height: 60, bg: (255, 255, 255), rects: [
        (PixelRect(x: 20, y: 20, w: 60, h: 10), (34, 34, 34)),
        (PixelRect(x: 20, y: 19, w: 60, h: 1), (250, 250, 250)),  // 笔画上沿一行几乎是白的过渡色，落在同一个量化格里
    ]) {
        let style = analyzeLine(raster, box: PixelRect(x: 16, y: 16, w: 68, h: 18))
        let isWhite = style.map { $0.bg.0 == 255 && $0.bg.1 == 255 && $0.bg.2 == 255 } ?? false
        check(isWhite, "白底应是精确的 255，实际 \(String(describing: style?.bg))")
    } else { check(false, "合成图 3c 画不出来") }

    // 4. 浅色底、深色字
    if let raster = makeImage(width: 200, height: 60, bg: (255, 255, 255), rects: [
        (PixelRect(x: 20, y: 20, w: 60, h: 10), (34, 34, 34)),
    ]) {
        let style = analyzeLine(raster, box: PixelRect(x: 16, y: 16, w: 68, h: 18))
        check(near(style?.bg, (255, 255, 255)), "浅色底：底色 \(String(describing: style?.bg))")
        check(near(style?.fg, (34, 34, 34)), "浅色底：字色 \(String(describing: style?.fg))")
    } else { check(false, "合成图 4 画不出来") }

    // 5. 彩色底（按钮）白字：底色要是按钮的蓝色，不是页面的白色
    if let raster = makeImage(width: 200, height: 60, bg: (255, 255, 255), rects: [
        (PixelRect(x: 10, y: 10, w: 180, h: 40), (45, 95, 209)),
        (PixelRect(x: 30, y: 24, w: 70, h: 10), (255, 255, 255)),
    ]) {
        let style = analyzeLine(raster, box: PixelRect(x: 26, y: 20, w: 78, h: 18))
        check(near(style?.bg, (45, 95, 209)), "按钮蓝底：底色 \(String(describing: style?.bg))")
        check(near(style?.fg, (255, 255, 255)), "按钮蓝底：字色 \(String(describing: style?.fg))")
    } else { check(false, "合成图 5 画不出来") }

    // 6. 纯色区域：只给底色，不给笔画
    if let raster = makeImage(width: 100, height: 40, bg: (60, 60, 64), rects: []) {
        let style = analyzeLine(raster, box: PixelRect(x: 10, y: 10, w: 50, h: 14))
        check(near(style?.bg, (60, 60, 64)), "纯色：底色 \(String(describing: style?.bg))")
        check(style?.ink == nil && style?.fg == nil, "纯色：不该有笔画 \(String(describing: style?.ink))")
    } else { check(false, "合成图 6 画不出来") }

    // 6b. 抗锯齿：笔画上下各有一行过渡色（半透明的边）。字色要取笔画本身的颜色，不能被过渡色拉淡；
    //     紧包围盒则要把过渡色那一行也算进去，否则译文盖不住原文的毛边
    if let raster = makeImage(width: 200, height: 60, bg: (30, 30, 30), rects: [
        (PixelRect(x: 50, y: 19, w: 40, h: 1), (115, 115, 115)),
        (PixelRect(x: 50, y: 20, w: 40, h: 6), (200, 200, 200)),
        (PixelRect(x: 50, y: 26, w: 40, h: 1), (115, 115, 115)),
    ]) {
        let style = analyzeLine(raster, box: PixelRect(x: 46, y: 16, w: 48, h: 16))
        check(near(style?.fg, (200, 200, 200)), "抗锯齿：字色应是笔画本身的 200，实际 \(String(describing: style?.fg))")
        check(style?.ink?.y == 19 && style?.ink?.h == 8, "抗锯齿：包围盒要含过渡色那两行 \(String(describing: style?.ink))")
    } else { check(false, "合成图 6b 画不出来") }

    // ── 评审后补的用例 ──

    /// 横向或纵向的线性渐变底（逐列 / 逐行 1 像素宽的矩形），再叠上若干矩形
    func gradientRects(width: Int, height: Int, from: (Int, Int, Int), to: (Int, Int, Int), vertical: Bool = false)
        -> [(PixelRect, (Int, Int, Int))] {
        let steps = vertical ? height : width
        return (0..<steps).map { step in
            let t = Double(step) / Double(max(1, steps - 1))
            let color = (Int(Double(from.0) + Double(to.0 - from.0) * t),
                         Int(Double(from.1) + Double(to.1 - from.1) * t),
                         Int(Double(from.2) + Double(to.2 - from.2) * t))
            return (vertical ? PixelRect(x: 0, y: step, w: width, h: 1) : PixelRect(x: step, y: 0, w: 1, h: height), color)
        }
    }

    // 4a. 中等强度的渐变底（评审员复现的 #4f46e5 → #9333ea 横向渐变 + 白字）：底色取两端平均，
    //     笔画范围必须是整行文字——以前远端的像素离「出现最多的那一格」太远被当成笔画，包围盒只到 83%，原文尾巴露在译文旁
    if let raster = makeImage(width: 300, height: 60, bg: (79, 70, 229), rects:
        gradientRects(width: 300, height: 60, from: (79, 70, 229), to: (147, 51, 234)) + [
            (PixelRect(x: 40, y: 24, w: 220, h: 10), (255, 255, 255)),
        ]) {
        let style = analyzeLine(raster, box: PixelRect(x: 36, y: 20, w: 228, h: 18))
        check(style?.ink?.x == 40 && style?.ink?.right == 260,
              "渐变底：笔画范围应是整行文字 x 40..<260，实际 \(String(describing: style?.ink))")
        check(near(style?.fg, (255, 255, 255)), "渐变底：字色应是白色，实际 \(String(describing: style?.fg))")
        check(near(style?.bg, (113, 60, 231), 12), "渐变底：底色应是两端的平均，实际 \(String(describing: style?.bg))")
    } else { check(false, "合成图 4a 画不出来") }

    // 4b. 很强的渐变：远端离平均色也超过笔画阈值，笔画判定不可信——保守处理：整个框外扩着盖、不给包围盒和字色
    if let raster = makeImage(width: 300, height: 60, bg: (30, 30, 60), rects:
        gradientRects(width: 300, height: 60, from: (30, 30, 60), to: (200, 60, 200)) + [
            (PixelRect(x: 40, y: 24, w: 220, h: 10), (255, 255, 255)),
        ]) {
        let box = PixelRect(x: 36, y: 20, w: 228, h: 18)
        let style = analyzeLine(raster, box: box)
        check(style?.ink == nil && style?.fg == nil, "很强的渐变：不给笔画包围盒和字色，实际 ink=\(String(describing: style?.ink)) fg=\(String(describing: style?.fg))")
        check((style?.cover?.x ?? 99) <= box.x && (style?.cover?.right ?? 0) >= box.right
              && (style?.cover?.y ?? 99) <= box.y && (style?.cover?.bottom ?? 0) >= box.bottom,
              "很强的渐变：遮盖范围必须把整个 Vision 框都盖住，实际 \(String(describing: style?.cover))")
    } else { check(false, "合成图 4b 画不出来") }

    // 4c. 纵向的强渐变同样要识别（「强」是相对窗口说的：窗口只有 26 行高，渐变要陡到窗口内的总变化 ≥ 2 倍阈值）
    if let raster = makeImage(width: 300, height: 80, bg: (0, 0, 0), rects:
        gradientRects(width: 300, height: 80, from: (0, 0, 0), to: (255, 120, 255), vertical: true) + [
            (PixelRect(x: 40, y: 34, w: 220, h: 10), (255, 255, 255)),
        ]) {
        let style = analyzeLine(raster, box: PixelRect(x: 36, y: 30, w: 228, h: 18))
        check(style?.ink == nil && style?.cover != nil, "纵向强渐变：应走保守处理，实际 ink=\(String(describing: style?.ink))")
    } else { check(false, "合成图 4c 画不出来") }

    // 4d. 很轻的渐变（总变化 < 30）：当成纯色，照常分析
    if let raster = makeImage(width: 300, height: 60, bg: (100, 100, 100), rects:
        gradientRects(width: 300, height: 60, from: (100, 100, 100), to: (108, 108, 108)) + [
            (PixelRect(x: 40, y: 24, w: 220, h: 10), (240, 240, 240)),
        ]) {
        let style = analyzeLine(raster, box: PixelRect(x: 36, y: 20, w: 228, h: 18))
        check(style?.ink?.x == 40 && near(style?.fg, (240, 240, 240)), "很轻的渐变：照常分析，实际 ink=\(String(describing: style?.ink)) fg=\(String(describing: style?.fg))")
    } else { check(false, "合成图 4d 画不出来") }

    // 5a. 表格线：横线从表格左边框一路延伸到窗口外，起点落在窗口里，还压进了 Vision 框的下沿——
    //     它贯穿整个框宽，不是笔画：包围盒只能是文字，右边的空白也不能被它截断
    if let raster = makeImage(width: 200, height: 80, bg: (255, 255, 255), rects: [
        (PixelRect(x: 10, y: 0, w: 1, h: 80), (190, 190, 190)),     // 表格左边框
        (PixelRect(x: 10, y: 36, w: 190, h: 1), (190, 190, 190)),   // 横线，在框内（框 y 20..<38）
        (PixelRect(x: 40, y: 24, w: 60, h: 10), (34, 34, 34)),      // 文字
    ]) {
        let style = analyzeLine(raster, box: PixelRect(x: 36, y: 20, w: 68, h: 18))
        check(style?.ink?.x == 40 && style?.ink?.right == 100 && style?.ink?.y == 24 && style?.ink?.bottom == 34,
              "表格线不是笔画：包围盒应是 x 40..<100、y 24..<34，实际 \(String(describing: style?.ink))")
        check(style?.room == 100, "文字右边到图边一直是空白：room 应为 100，实际 \(String(describing: style?.room))")
    } else { check(false, "合成图 5a 画不出来") }

    // 5b. 粗体字把框填得很满（框里 67% 是字，上下各留着两行空边）：底色要靠框外的留白才取得对
    //     （只在框内取，众数会变成字色）
    if let raster = makeImage(width: 200, height: 60, bg: (30, 30, 30), rects: [
        (PixelRect(x: 50, y: 16, w: 40, h: 16), (200, 200, 200)),
    ]) {
        let style = analyzeLine(raster, box: PixelRect(x: 46, y: 14, w: 48, h: 20))
        check(near(style?.bg, (30, 30, 30)) && near(style?.fg, (200, 200, 200)),
              "粗体字把框填满：底色仍要取留白的颜色，实际 bg=\(String(describing: style?.bg)) fg=\(String(describing: style?.fg))")
    } else { check(false, "合成图 5b 画不出来") }

    // 6a. 阈值上限 60：白字黑底，最大反差 765，阈值按 12% 会到 91——淡边（反差 66）就被丢了，译文四周留一圈原文的毛边
    if let raster = makeImage(width: 200, height: 60, bg: (0, 0, 0), rects: [
        (PixelRect(x: 50, y: 19, w: 40, h: 1), (22, 22, 22)),       // 抗锯齿的淡边：反差 66
        (PixelRect(x: 50, y: 20, w: 40, h: 8), (255, 255, 255)),
    ]) {
        let style = analyzeLine(raster, box: PixelRect(x: 46, y: 16, w: 48, h: 16))
        check(style?.ink?.y == 19, "阈值封顶 60：反差 66 的淡边要算笔画，包围盒起点应是 19，实际 \(String(describing: style?.ink))")
    } else { check(false, "合成图 6a 画不出来") }

    // 6b. 阈值下限 18：低反差的字（反差 99）阈值只有 18，噪点（反差 15）不能算笔画
    if let raster = makeImage(width: 200, height: 60, bg: (30, 30, 30), rects: [
        (PixelRect(x: 50, y: 19, w: 40, h: 1), (35, 35, 35)),       // 噪点：反差 15
        (PixelRect(x: 50, y: 20, w: 40, h: 8), (63, 63, 63)),
    ]) {
        let style = analyzeLine(raster, box: PixelRect(x: 46, y: 16, w: 48, h: 16))
        check(style?.ink?.y == 20, "阈值下限 18：反差 15 的噪点不算笔画，包围盒起点应是 20，实际 \(String(describing: style?.ink))")
    } else { check(false, "合成图 6b 画不出来") }

    // 6c. 最大反差不到 24：几乎是纯色，没有可见的文字，不能硬造出笔画
    if let raster = makeImage(width: 200, height: 60, bg: (30, 30, 30), rects: [
        (PixelRect(x: 50, y: 20, w: 40, h: 8), (37, 37, 37)),       // 反差 21
    ]) {
        let style = analyzeLine(raster, box: PixelRect(x: 46, y: 16, w: 48, h: 16))
        check(style?.ink == nil && style?.fg == nil, "反差不到 24：不该有笔画，实际 \(String(describing: style?.ink))")
    } else { check(false, "合成图 6c 画不出来") }

    // 6d. 文字中间夹着一条贯穿框高的白竖线（输入框里的分隔符）：字色要取文字的灰，不能被竖线拉亮。
    //     竖线要够宽（12 像素，占统计的 3 成），不然「严格 / 不严格」两种统计得出同一个阈值，用例就分不出来
    if let raster = makeImage(width: 200, height: 60, bg: (30, 30, 30), rects: [
        (PixelRect(x: 20, y: 22, w: 25, h: 8), (150, 150, 150)),
        (PixelRect(x: 45, y: 18, w: 12, h: 16), (255, 255, 255)),  // 12 像素宽、贯穿整个框高（框 y 18..<34）
        (PixelRect(x: 57, y: 22, w: 25, h: 8), (150, 150, 150)),
    ]) {
        let style = analyzeLine(raster, box: PixelRect(x: 16, y: 18, w: 70, h: 16))
        check(near(style?.fg, (150, 150, 150), 4), "贯穿框高的竖线不是笔画：字色应是 150，实际 \(String(describing: style?.fg))")
    } else { check(false, "合成图 6d 画不出来") }

    // 7. 色彩管理：截图带的是显示器的色彩空间（Display P3），读出来的必须是转进 sRGB 之后的值——
    //    直接当 sRGB 用，饱和色会发灰。用 CoreGraphics 自己的转换结果当参照
    if let p3 = CGColorSpace(name: CGColorSpace.displayP3), let srgb = CGColorSpace(name: CGColorSpace.sRGB),
       let context = CGContext(data: nil, width: 4, height: 4, bitsPerComponent: 8, bytesPerRow: 0, space: p3,
                               bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue),
       let source = CGColor(colorSpace: p3, components: [0.8, 0.3, 0.3, 1]),
       let converted = source.converted(to: srgb, intent: .defaultIntent, options: nil)?.components, converted.count >= 3 {
        context.setFillColor(source)
        context.fill(CGRect(x: 0, y: 0, width: 4, height: 4))
        if let image = context.makeImage(), let raster = Raster(cgImage: image) {
            func byte(_ value: CGFloat) -> Int { Int((min(1, max(0, value)) * 255).rounded()) }
            let expected = (byte(converted[0]), byte(converted[1]), byte(converted[2]))
            check(near(raster.rgb(1, 1), expected, 2), "P3 → sRGB：应是 \(expected)，实际 \(raster.rgb(1, 1))")
            check(abs(expected.0 - 204) >= 6, "这条用例要能分得出「转了」和「没转」：P3 的 204 转成 sRGB 应差 6 以上，实际 \(expected.0)")
        } else { check(false, "P3 图读不出像素") }
    } else { check(false, "合成图 7（P3）画不出来") }

    // ── 第二轮评审后补的用例（我上一轮修复引入的两个回归）──

    // 8a. 平色底 + 软边（圆角 / 阴影）：留白带的颜色从外面的浅色经过一步半透明衰减才到按钮的蓝，
    //     两步各占总变化的约一半——满足「平滑渐变」的形式判据，但底色其实是平的（出现最多的那一格占了窗口大半）。
    //     误判的后果很糟：底色被换成两端的平均色，颜色整个反过来。必须仍按平色分析
    if let raster = makeImage(width: 200, height: 60, bg: (0, 122, 255), rects: [
        (PixelRect(x: 0, y: 0, w: 45, h: 60), (231, 231, 234)),      // 按钮外面的页面色
        (PixelRect(x: 45, y: 0, w: 11, h: 60), (115, 177, 244)),     // 一步半透明的阴影 / 圆角过渡
        (PixelRect(x: 60, y: 24, w: 50, h: 10), (255, 255, 255)),    // 白字
    ]) {
        let style = analyzeLine(raster, box: PixelRect(x: 50, y: 20, w: 60, h: 18))
        check(near(style?.bg, (0, 122, 255), 4), "平色底 + 软边：底色应是按钮的蓝，实际 \(String(describing: style?.bg))")
        check(near(style?.fg, (255, 255, 255)), "平色底 + 软边：字色应是白，实际 \(String(describing: style?.fg))")
        check(style?.ink?.x == 60 && style?.ink?.right == 110, "平色底 + 软边：笔画范围应是 x 60..<110，实际 \(String(describing: style?.ink))")
    } else { check(false, "合成图 8a 画不出来") }

    // 8b. 紧框里的字：Vision 的框比字形还矮（大图上常见），N、H、d、l 的竖笔和下划线占满了框，
    //     但它们最多越出框一点点，不是线条——要算进笔画和遮盖范围，否则字尾的竖笔会露在译文旁边，room 也会被误报成 0
    if let raster = makeImage(width: 200, height: 60, bg: (255, 255, 255), rects: [
        (PixelRect(x: 40, y: 20, w: 3, h: 14), (34, 34, 34)),        // 竖笔：正好占满框高（框 y 20..<34）
        (PixelRect(x: 52, y: 26, w: 12, h: 3), (34, 34, 34)),        // 横画
        (PixelRect(x: 73, y: 20, w: 3, h: 14), (34, 34, 34)),        // 另一根竖笔：占满框高
        (PixelRect(x: 40, y: 33, w: 36, h: 1), (34, 34, 34)),        // 下划线：落在框的最后一行，只到文字两端
    ]) {
        let style = analyzeLine(raster, box: PixelRect(x: 40, y: 20, w: 36, h: 14))
        check(style?.ink?.x == 40 && style?.ink?.right == 76 && style?.ink?.y == 20 && style?.ink?.bottom == 34,
              "占满框的竖笔 / 下划线要算笔画：包围盒应是 x 40..<76、y 20..<34，实际 \(String(describing: style?.ink))")
        check(style?.room == 124, "右边一直空到图边：room 应为 124，不能因为竖笔被剔掉而误报，实际 \(String(describing: style?.room))")
    } else { check(false, "合成图 8b 画不出来") }

    // 8c. 表格线从窗口里（框的左边几个像素处）才开始，一直延伸到图边、贯穿框宽：这是线条，不是笔画。
    //     这条用例钉住「按 Vision 框判断」——退回「横穿整个窗口」就会漏掉它（线的起点在窗口里，窗口左边一截是空的）
    if let raster = makeImage(width: 200, height: 80, bg: (255, 255, 255), rects: [
        (PixelRect(x: 30, y: 36, w: 170, h: 1), (190, 190, 190)),   // 起点 x=30 在窗口（27..）里、框（36..）外
        (PixelRect(x: 40, y: 24, w: 60, h: 10), (34, 34, 34)),
    ]) {
        let style = analyzeLine(raster, box: PixelRect(x: 36, y: 20, w: 68, h: 18))
        check(style?.ink?.x == 40 && style?.ink?.right == 100 && style?.ink?.bottom == 34,
              "起点在窗口里的表格线也是线条：包围盒应是 x 40..<100、y 24..<34，实际 \(String(describing: style?.ink))")
    } else { check(false, "合成图 8c 画不出来") }

    // 7. 框在图外 / 半个在图外 / 零尺寸：不能崩，该给 nil 的给 nil
    if let raster = makeImage(width: 100, height: 40, bg: (30, 30, 30), rects: [
        (PixelRect(x: 5, y: 5, w: 20, h: 8), (220, 220, 220)),
    ]) {
        check(analyzeLine(raster, box: PixelRect(x: 500, y: 500, w: 10, h: 10)) == nil, "框在图外应为 nil")
        check(analyzeLine(raster, box: PixelRect(x: -50, y: -50, w: 10, h: 10)) == nil, "框在图外（负坐标）应为 nil")
        check(analyzeLine(raster, box: PixelRect(x: 10, y: 10, w: 0, h: 0)) == nil, "零尺寸应为 nil")
        let edge = analyzeLine(raster, box: PixelRect(x: -10, y: -4, w: 40, h: 20))
        check(edge != nil && edge?.ink != nil, "框压着图边：只分析图内的部分")
        // 随机框：只要不崩
        var seed: UInt64 = 0x9E3779B97F4A7C15
        func next(_ bound: Int) -> Int {
            seed = seed &* 6364136223846793005 &+ 1442695040888963407
            return Int((seed >> 33) % UInt64(bound))
        }
        for _ in 0..<3000 {
            _ = analyzeLine(raster, box: PixelRect(x: next(200) - 50, y: next(120) - 40, w: next(90), h: next(50)))
        }
    } else { check(false, "合成图 7 画不出来") }


    // 其它文字（日文假名、韩文、阿拉伯文、泰文）：补第三遍的触发条件与采信条件
    // 区块边界：每个区间的头尾都钉住，往外一格就不是；同一区块里再按 general category 分字母和记号
    func glyph(_ value: UInt32) -> ForeignGlyph? { foreignGlyph(of: Unicode.Scalar(value)!) }
    let letters: [(ForeignScript, [UInt32])] = [
        (.kana, [0x3041, 0x3096, 0x309F, 0x30A1, 0x30FA, 0x30FF, 0x31F0, 0x31FF, 0xFF66, 0xFF6F, 0xFF71, 0xFF9D]),
        (.hangul, [0x1100, 0x11FF, 0xAC00, 0xD7A3]),
        (.arabic, [0x0621, 0x063F, 0x0641, 0x064A, 0x0671, 0x06D3, 0x06D5, 0x06EE, 0x06FF, 0x0750, 0x077F, 0x08A0, 0xFB50, 0xFD3D, 0xFDFA, 0xFE70, 0xFEFC]),
        (.thai, [0x0E01, 0x0E2F, 0x0E30, 0x0E32, 0x0E33, 0x0E40, 0x0E44, 0x0E45]),
    ]
    for (script, points) in letters {
        for point in points { check(glyph(point) == .letter(script), "foreignGlyph：U+\(String(point, radix: 16, uppercase: true)) 应是 \(script) 的字母，实际 \(String(describing: glyph(point)))") }
    }
    let joiners: [(ForeignScript, [UInt32])] = [
        (.kana, [0x3099, 0x309A, 0x309D, 0x309E, 0x30FC, 0x30FD, 0x30FE, 0xFF70, 0xFF9E, 0xFF9F]),
        (.arabic, [0x0640, 0x064B, 0x065F, 0x0670, 0x08FF]),
        (.thai, [0x0E31, 0x0E34, 0x0E3A, 0x0E46, 0x0E47, 0x0E4E]),
    ]
    for (script, points) in joiners {
        for point in points { check(glyph(point) == .joiner(script), "foreignGlyph：U+\(String(point, radix: 16, uppercase: true)) 应是 \(script) 的记号，实际 \(String(describing: glyph(point)))") }
    }
    // 不是：没分配的码位、标点、数字、符号、货币、谚文兼容字母、半角中点与半角谚文填充符，以及别的文字
    for point: UInt32 in [
        0x3040, 0x3097, 0x309B, 0x30A0, 0x30FB, 0x31EF, 0xFF65, 0xFFA0, 0x10FF, 0x3131, 0x3164, 0x318E, 0xD7A4,
        0x0600, 0x060C, 0x0660, 0x066A, 0x06D4, 0x06DD, 0x06F0, 0x0780, 0xFD3E, 0xFD3F, 0xFDFC, 0xFDFD, 0xFDFF, 0xFE6F, 0xFEFD, 0xFEFF,
        0x0E00, 0x0E3B, 0x0E3F, 0x0E4F, 0x0E50, 0x0E7F,
    ] {
        // 0x0780（它拿字母）、0x3131（谚文兼容字母）、0x3164（谚文填充符）虽然是字母，但不在要认的区块里
        check(glyph(point) == nil, "foreignGlyph：U+\(String(point, radix: 16, uppercase: true)) 不是补第三遍要认的字母，实际 \(String(describing: glyph(point)))")
    }
    for text in ["日", "A", "1", " ", "।", "א", "α", "я", "ñ", "★", "，", "़"] {
        check(glyph(text.unicodeScalars.first!.value) == nil, "foreignGlyph：「\(text)」不是补第三遍要认的文字")
    }
    func runs(_ text: String) -> String { let r = foreignRuns(text); return "\(r.longest)/\(r.longestOutsideKana)/\(r.segments)" }
    check(runs("") == "0/0/0" && runs("Hello 世界") == "0/0/0", "foreignRuns：没有这几种文字：\(runs("Hello 世界"))")
    check(runs("ありがとう") == "5/0/1", "foreignRuns：一整段假名：\(runs("ありがとう"))")
    check(runs("ホーム") == "2/0/1", "foreignRuns：长音符接着算这一段，但自己不算个数：\(runs("ホーム"))")
    check(runs("ー") == "0/0/0" && runs("ーホ") == "1/0/0" && runs("a ー b") == "0/0/0", "foreignRuns：长音符自己不起头：\(runs("ー")) \(runs("ーホ"))")
    check(runs("ｰｰｰ") == "0/0/0" && runs("ｱｰｲ") == "2/0/1", "foreignRuns：半角长音符也是记号：\(runs("ｰｰｰ")) \(runs("ｱｰｲ"))")
    check(runs("ゔ゛") == "1/0/0" && runs("か\u{3099}き") == "2/0/1", "foreignRuns：假名的浊点是记号：\(runs("か\u{3099}き"))")
    check(runs("いすゞず") == "3/0/1", "foreignRuns：重复符号接着算、不算个数、不打断：\(runs("いすゞず"))")
    check(runs("設定をする") == "3/0/1", "foreignRuns：汉字打断，假名各算各的：\(runs("設定をする"))")
    check(runs("あい\u{064B}う") == "2/0/1", "foreignRuns：别种文字的记号（阿拉伯文元音符号）打断假名：\(runs("あい\u{064B}う"))")
    check(runs(String(repeating: "う", count: 17)) == "1/0/0" && runs("ههههه") == "1/1/0", "foreignRuns：同一个字母重复一长串只算 1 个：\(runs(String(repeating: "う", count: 17)))")
    check(runs("ああいい") == "2/0/1" && runs("ココア") == "2/0/1" && runs("ううつつううつつ") == "2/0/1", "foreignRuns：按不同的字母算：\(runs("ああいい")) \(runs("ココア"))")
    check(runs("ありがとう あい") == "5/0/2", "foreignRuns：最长的一段不被后面短的覆盖：\(runs("ありがとう あい"))")
    check(runs("う 설 ع ก") == "1/1/0", "foreignRuns：单个字不算段：\(runs("う 설 ع ก"))")
    check(runs("うつ 설정") == "2/2/2", "foreignRuns：两段各 2 个：\(runs("うつ 설정"))")
    check(runs("あいう한국어") == "3/3/2", "foreignRuns：换了一种文字就断开：\(runs("あいう한국어"))")
    check(runs("ةمـلك") == "4/4/1" && runs("ـ") == "0/0/0", "foreignRuns：延长符在一段之中接着算、不算个数：\(runs("ةمـلك")) \(runs("ـ"))")
    check(runs("ก็ตั้งค่า") == "5/5/1", "foreignRuns：泰文的声调、元音符号接着算、不算个数：\(runs("ก็ตั้งค่า"))")
    check(runs("ที่") == "1/1/0" && runs("\u{064B}\u{064C}\u{064D}") == "0/0/0" && runs("بَ") == "1/1/0", "foreignRuns：一个泰文音节、只有元音符号的串都不够：\(runs("ที่")) \(runs("بَ"))")
    check(runs("ㅡㅡㅡ ㅣㅣㅣ ㅁㅁㅁ ㅋㅋㅋ") == "0/0/0" && runs("﴾﴿﴾ ﷼﷽") == "0/0/0", "foreignRuns：谚文兼容字母、装饰括号、货币与宗教套语符号不是字母")
    check(runs("あ1い2う") == "1/0/0", "foreignRuns：数字打断：\(runs("あ1い2う"))")

    func foreign(_ text: String, _ confidence: Float, _ box: CGRect = CGRect(x: 0.1, y: 0.5, width: 0.2, height: 0.04)) -> PassLine {
        PassLine(text: text, box: box, confidence: confidence)
    }
    func evidence(_ lines: [PassLine], imageHeight: Double = 1000, tiny: Bool = false, chinese: [PassLine] = [], english: [PassLine] = []) -> Bool {
        hasForeignText(lines, imageHeight: imageHeight, tiny: tiny, chineseFirst: chinese, englishFirst: english)
    }
    check(evidence([foreign("ありがとう", 0.5)]), "hasForeignText：连着 3 个以上、置信度 0.5：采信")
    check(evidence([foreign("ダウンロード", 0.5)]), "hasForeignText：ダウンロード 连着 5 个字母（长音符不算个数）：采信")
    check(evidence([foreign("あいう", 0.5)]) && evidence([foreign("حفظ", 0.5)]) && evidence([foreign("บันทึก", 0.5)]), "hasForeignText：正好连着 3 个不同的字母、置信度 0.5：采信")
    check(!evidence([foreign(String(repeating: "う", count: 17), 0.5)]) && !evidence([foreign("Vううううううううううううううううう", 0.5)], tiny: true), "hasForeignText：同一个假名重复一长串（小字、噪点）：不采信（真实网页里 8 像素高的一行被读成 17 个 `う`）")
    check(!evidence([foreign("ココア", 0.5)]) && evidence([foreign("ココア", 0.99)]), "hasForeignText：ココア 是 2 个不同的字母：要置信度满才采信")
    check(evidence([foreign("설정", 1)]), "hasForeignText：只有 2 个字、置信度满：采信（很短的选区）")
    check(evidence([foreign("ホーム", 1)]), "hasForeignText：ホーム 2 个字母、置信度满：采信")
    check(!evidence([foreign("ホーム", 0.5)]), "hasForeignText：ホーム 2 个字母、置信度 0.5：不采信（长音符不算个数）")
    check(!evidence([foreign("オー", 1)]), "hasForeignText：只有 1 个字母 + 长音符：不采信（`才一` 被读成 `オー`）")
    check(!evidence([foreign("オー", 1)], tiny: true), "hasForeignText：很小的图里也一样")
    check(!evidence([foreign("설정", 0.5)]), "hasForeignText：只有 2 个字、置信度 0.5：不采信（图标读歪的 `うつ` 就是这样）")
    check(!evidence([foreign("설정", 0.98)]), "hasForeignText：置信度 0.98 不算满")
    check(evidence([foreign("설정", 0.99)]), "hasForeignText：置信度 0.99 算满")
    check(!evidence([foreign("ありがとう", 0.3)]), "hasForeignText：置信度 0.3 的行不看")
    check(!evidence([foreign("ありがとう", 0.49)]), "hasForeignText：置信度 0.49 的行不看")
    check(!evidence([foreign("う", 1), foreign("스", 1), foreign("ー", 1), foreign("ع", 1)]), "hasForeignText：单个字、一堆也不采信")
    check(evidence([foreign("うつ", 0.5), foreign("설정", 0.5)]), "hasForeignText：两段（各 2 个字，在不同的行里）：采信")
    check(!evidence([foreign("うつ", 0.5), foreign("う", 0.5)]), "hasForeignText：一段 2 个字 + 单个字：不够")
    check(!evidence([foreign("ありがとう", 1, CGRect(x: 0.1, y: 0.5, width: 0.2, height: 0.006))]), "hasForeignText：框高 6 像素（1000 × 0.006）不是能读的字")
    check(evidence([foreign("ありがとう", 1, CGRect(x: 0.1, y: 0.5, width: 0.2, height: 0.007))]), "hasForeignText：框高 7 像素够了")
    check(!evidence([foreign("ありがとう", 1)], imageHeight: 100), "hasForeignText：同一个框在 100 像素高的图里只有 4 像素：不采信")
    check(!evidence([]) && !evidence([foreign("Hello 世界", 1)]), "hasForeignText：没有这几种文字：不采信")
    check(!evidence([foreign("ㅡㅡㅡ", 1), foreign("ㅣㅣㅣ", 1), foreign("﴾﴿﴾", 1), foreign("\u{3164}\u{3164}\u{3164}", 1), foreign("ｰｰｰ", 1), foreign("ًٌٍ", 1)]),
          "hasForeignText：线条、方框、装饰括号、不可见填充符、记号堆在一起不是字母")
    check(!evidence([foreign("ที่", 1), foreign("بَ", 1)]), "hasForeignText：一个泰文音节（声调符号）、一个带元音符号的阿拉伯字母：每行只有 1 个字母，不采信")
    // 很小的图：韩文、阿拉伯文、泰文两个字母、置信度 0.5 也采信；假名不放宽
    check(evidence([foreign("설정", 0.5)], tiny: true), "hasForeignText：很小的图里，韩文 2 个字、置信度 0.5：采信")
    check(evidence([foreign("ลบ", 0.5)], tiny: true) && evidence([foreign("حفظ", 0.5)], tiny: true), "hasForeignText：很小的图里，泰文、阿拉伯文也一样")
    check(!evidence([foreign("うつ", 0.5)], tiny: true) && !evidence([foreign("ホーム", 0.5)], tiny: true), "hasForeignText：很小的图里，假名不放宽（形近的汉字最容易在这里冒出来）")
    check(!evidence([foreign("설", 0.5)], tiny: true) && !evidence([foreign("설정", 0.49)], tiny: true), "hasForeignText：很小的图里，1 个字、置信度不到 0.5 也不采信")
    // 放宽的那条还要求外文占多数：一行中文里夹着两个被读成谚文的杂点不是韩文
    check(!evidence([foreign("4.10.3途川作・・・・・・・", 0.5), foreign("1102mm래퍼", 0.5), foreign("1.", 0.5)], tiny: true), "hasForeignText：很小的图里，中文行 + 两个杂点（谚文 2 个、其余字母 5 个）：不采信")
    let hanPlace = CGRect(x: 0.1, y: 0.5, width: 0.2, height: 0.04)
    check(!evidence([foreign("마음 미", 0.5, hanPlace)], tiny: true, chinese: [pass("品吕回", hanPlace, 0.5)]) && evidence([foreign("마음 미", 0.5, hanPlace)], tiny: true, chinese: [pass("品吕", hanPlace, 0.5)]) && evidence([foreign("마음 미", 0.5, hanPlace)], tiny: true), "hasForeignText：很小的图里，中文优先在同一位置读出的汉字不少于谚文字母：是把中文读歪了")
    check(evidence([foreign("팀 채팅", 0.5, hanPlace)], tiny: true, chinese: [pass("昌邧岩", hanPlace, 0.3)]), "hasForeignText：很小的图里，中文优先 0.3 低置信度乱码汉字不得压掉真实韩文")
    check(!evidence([foreign("ทน", 0.5, hanPlace)], tiny: true, english: [pass("nu", hanPlace, 1)]) && !evidence([foreign("ทนท", 0.5, hanPlace)], tiny: true, english: [pass("nun", hanPlace, 1)])
          && evidence([foreign("ทน", 0.5, hanPlace)], tiny: true, english: [pass("15, Lies", hanPlace, 1)]) && evidence([foreign("ทน", 0.5, hanPlace)], tiny: true, english: [pass("nuxyz", hanPlace, 1)]) && evidence([foreign("ทน", 0.5, hanPlace)], tiny: true),
          "hasForeignText：很小的图里，英文优先在同一位置读出字母数相当的纯拉丁字母串（`nu`）：是英文，不是泰文")
    check(evidence([foreign("설정", 0.5), foreign("Wi", 1)], tiny: true), "hasForeignText：很小的图里，外文字母正好占一半：采信")
    check(evidence([foreign("설정", 0.5), foreign("Settings and more text", 0.3)], tiny: true), "hasForeignText：算占比时置信度不到 0.5 的行不看（和采信看的是同一批行）")
    check(evidence([foreign("설정", 0.5), foreign("Settings and more text", 1, CGRect(x: 0.1, y: 0.2, width: 0.2, height: 0.005))], tiny: true), "hasForeignText：框高不到 7 像素的行也不看")
    check(!evidence([foreign("설정", 0.5), foreign("Wif", 1)], tiny: true), "hasForeignText：外文字母 2 个、其它 3 个：不到一半，不采信")
    check(evidence([foreign("설정", 0.5), foreign("12:30", 1)], tiny: true), "hasForeignText：数字不算字母")
    check(!evidence([foreign("설정", 0.5), foreign("取消取消", 0.5)], tiny: true) && evidence([foreign("설정", 0.99), foreign("取消取消取消", 0.5)], tiny: true), "hasForeignText：汉字算字母（占多数就不采信）；置信度满的另算，不看占比")
    func counts(_ text: String) -> String { let c = letterCounts(text); return "\(c.foreign)/\(c.han)/\(c.other)" }
    check(counts("1102mm래퍼") == "2/0/2" && counts("ホーム") == "2/0/0" && counts("設定を") == "1/2/0" && counts("12:30 ٣٠") == "0/0/0" && counts("Hello 世界") == "0/2/5" && counts("Привет ñ") == "0/0/7" && counts("a\u{02BC}b") == "0/0/3",
          "letterCounts：\(counts("1102mm래퍼")) \(counts("ホーム")) \(counts("設定を")) \(counts("Hello 世界")) \(counts("Привет ñ"))")
    // 每一行要连贯：外文字母不少于其它字母（汉字不算）
    check(isCoherentForeignLine("ありがとう") && isCoherentForeignLine("設定を保存") && isCoherentForeignLine("ab あい") && !isCoherentForeignLine("abc あい") && isCoherentForeignLine("あい abc 日本語") == false,
          "isCoherentForeignLine：外文字母 ≥ 其它字母（汉字不算）")
    check(!evidence([foreign("uan Supe oi6 เมา m kba nu uan ibu nu m pn", 0.5)]) && !evidence([foreign("uan Supe oi6 เมา m kba nu uan ibu nu m pn", 0.5)], tiny: true), "hasForeignText：一行拉丁乱码里碰巧夹着 3 个泰文字母：不采信（选区切掉上一行的一半）")
    check(evidence([foreign("เมา", 0.5)]) && evidence([foreign("abc เมา", 0.5)]) && !evidence([foreign("abcd เมา", 0.5)]), "hasForeignText：行里外文字母不少于其它字母才算（3 个对 3 个够，3 个对 4 个不够）")
    check(evidence([foreign("Bluetoothデバイスを接続", 0.5), foreign("ありがとう", 0.5)]) && !evidence([foreign("Bluetoothデバイスを接続", 0.99)]), "hasForeignText：夹着英文词的整行不连贯，不单独当证据；同一页里别的行连贯就行")
    check(!evidence([foreign("설정", 0.5)], tiny: false), "hasForeignText：不小的图里不放宽")
    // 形近字：第三遍把中文读成片假名，中文优先在同一位置读出了那几个汉字
    let place = CGRect(x: 0.1, y: 0.5, width: 0.2, height: 0.04)
    func explained(_ text: String, _ chinese: [PassLine]) -> Bool { isExplainedByChinese(foreign(text, 1, place), chineseFirst: chinese) }
    check(explained("オー", [pass("才一", place, 0.5)]), "形近字：`才一` 读成 `オー`：解释得了")
    check(explained("カーハー", [pass("力一八一", place, 0.5)]) && explained("@カー", [pass("@力一", place, 0.5)]), "形近字：`力一八一`、`@力一` 也是")
    check(explained("吉トカ", [pass("吉卜力", place, 0.3)]), "形近字：汉字和假名混着，汉字也在中文那遍的结果里：解释得了")
    check(!explained("オー", []) && !explained("オー", [pass("才一", rect(0.1, 0.2), 0.5)]), "形近字：中文优先没读到、或读在别处：解释不了")
    check(!explained("オー", [pass("J-", place, 0.5)]), "形近字：中文优先读成了别的东西：解释不了")
    check(!explained("カーハー", [pass("力一", place, 0.5)]), "形近字：有一个假名（ハ）在中文那遍里找不到形近的汉字：解释不了")
    check(!explained("ホーム", [pass("术一么", place, 0.5)]), "形近字：ホ、ム 没有长得一模一样的汉字：解释不了，真的日文照常采信")
    check(!explained("吉トカ", [pass("卜力", place, 0.3)]), "形近字：混在里面的汉字（吉）不在中文那遍的结果里：解释不了")
    check(!explained("설정", [pass("设置", place, 0.5)]) && !explained("Hello", [pass("设置", place, 0.5)]), "形近字：不含假名的行不归它管")
    check(!explained("オー설정", [pass("才一", place, 0.5)]), "形近字：夹着韩文：解释不了")
    check(!isExplainedByChinese(foreign("オー", 1, CGRect(x: 0.1, y: 0.5, width: 0, height: 0.04)), chineseFirst: [pass("才一", place, 0.5)]), "形近字：没有面积的框不解释")
    let half = CGRect(x: 0.1, y: 0.5, width: 0.1, height: 0.04)   // 只盖住这一行的一半：不算「同一位置」的下限
    check(isExplainedByChinese(foreign("オー", 1, place), chineseFirst: [pass("才一", half, 0.5)]), "形近字：中文那一行盖住这一行的一半：算同一位置")
    check(!isExplainedByChinese(foreign("オー", 1, place), chineseFirst: [pass("才一", CGRect(x: 0.1, y: 0.5, width: 0.0999, height: 0.04), 0.5)]), "形近字：盖不到一半：不算")
    for (kana, han) in kanaLookalikes {
        check((glyph(kana.value) == .letter(.kana) || glyph(kana.value) == .joiner(.kana)) && isHan(han) && kana != han, "形近字表：\(kana) → \(han) 要是一个假名和一个汉字")
    }
    // 评审里的那批：形近字的两两组合在中文优先读对了的前提下全部解释得了
    check(evidence([foreign("カーハー", 1, place)], chinese: [pass("力一八一", place, 0.5)]) == false, "hasForeignText：`力一八一` 读成 `カーハー`（置信度满）：不采信")
    check(evidence([foreign("カーハー", 1, place)], chinese: []) == true, "hasForeignText：中文优先什么也没读到时 `カーハー`（2 个字母、置信度满）：照常采信")
    check(evidence([foreign("エロカタトハニチミ", 0.5, place)], chinese: [pass("工口力夕卜八二千三", place, 0.5)]) == false, "hasForeignText：9 个形近字读成 9 个片假名：不采信")
    check(evidence([foreign("エロカタトハニチミ", 0.5, place)], chinese: [pass("工口力夕卜", place, 0.5)]) == true, "hasForeignText：中文那遍只读出一部分，剩下的解释不了：采信")

    // 文字区域的覆盖比例
    let region = rect(0.1, 0.5, 0.2)
    func cover(_ lines: [PassLine], _ confidence: Float = 0.5, _ regions: [CGRect]? = nil) -> Double? {
        textCoverage(rects: regions ?? [region], lines: lines, minConfidence: confidence)
    }
    check(cover([]) == 0 && cover([pass("x", region)]) == 1, "textCoverage：全盖住是 1、没有行是 0")
    check(abs((cover([pass("x", rect(0.1, 0.5, 0.1))]) ?? -1) - 0.5) < 1e-9, "textCoverage：盖一半是 0.5：\(String(describing: cover([pass("x", rect(0.1, 0.5, 0.1))])))")
    check(cover([pass("x", region, 0.3)]) == 0 && cover([pass("x", region, 0.3)], 0.3) == 1, "textCoverage：置信度不够的行不算")
    check(cover([pass("x", region), pass("y", region)]) == 1, "textCoverage：几行叠在一起也不超过 1")
    check(cover([pass("x", rect(0.1, 0.9, 0.2))]) == 0, "textCoverage：没碰到")
    check(cover([pass("x", region)], 0.5, []) == nil && cover([pass("x", region)], 0.5, [CGRect.zero]) == nil, "textCoverage：没有（有面积的）文字区域是 nil")
    let twoRegions = [rect(0.1, 0.5, 0.1), rect(0.5, 0.5, 0.3)]   // 面积 1 : 3
    check(abs((cover([pass("x", rect(0.1, 0.5, 0.1))], 0.5, twoRegions) ?? -1) - 0.25) < 1e-9, "textCoverage：按面积加权")

    // 要不要补第三遍
    func tries(_ chinese: [PassLine]?, _ english: [PassLine]?, rects: [CGRect], mp: Double = 1, chosen: [PassLine]? = nil, chosenIsChinese: Bool = false) -> Bool {
        shouldTryAutomaticLanguage(
            chineseFirst: chinese, englishFirst: english, chosen: chosen ?? (english ?? []), chosenIsChinese: chosenIsChinese,
            megapixels: mp, textRects: { rects }
        )
    }
    let okLine = pass("Hello", region, 1)
    check(tries([], [], rects: [region]), "触发：两遍都什么也没读到")
    check(tries(nil, [], rects: []), "触发：一遍失败、另一遍什么也没读到")
    check(!tries(nil, [okLine], rects: [region]), "不触发：一遍失败、另一遍盖住了文字区域")
    check(!tries([], [okLine], rects: [region]), "不触发：英文优先盖住了文字区域")
    check(!tries([pass("设置", region, 1)], [pass("X#5127", other)], rects: [region], chosen: [pass("设置", region, 1)], chosenIsChinese: true), "不触发：中文优先盖住了文字区域（中文页）")
    check(tries([pass("麥更", rect(0.1, 0.5, 0.05), 0.5)], [pass("BESTA", rect(0.1, 0.9), 0.5)], rects: [region]), "触发：两遍都只盖住一小块")
    check(tries([], [pass("BESTA", region, 0.3)], rects: [region]), "触发：盖住了，但置信度只有 0.3（读歪的乱码）")
    check(!tries([], [pass("Hello", rect(0.1, 0.5, 0.17), 0.5)], rects: [region]), "不触发：覆盖 0.85 ≥ 0.8")
    check(tries([], [pass("Hello", rect(0.1, 0.5, 0.15), 0.5)], rects: [region]), "触发：覆盖 0.75 < 0.8")
    check(tries([], [pass("Hi", row, 0.5)], rects: []), "触发：没检测到区域、置信度只有 0.5")
    check(tries([], [pass("Hi", row, 0.65)], rects: []), "触发：没检测到区域、置信度 0.65 < 0.7")
    check(tries([], [pass("Hi", row, 0.69)], rects: []), "触发：没检测到区域、置信度 0.69 < 0.7")
    check(!tries([], [pass("Hi", row, 0.7)], rects: []), "不触发：没检测到区域、置信度 0.7")
    check(!tries([], [pass("Hi", row, 0.3), pass("Yo", other, 1)], rects: []), "不触发：没检测到区域，最高置信度 1")
    // 不大的图（≤ 2.5 百万像素）里置信度 0.3 的行不算盖住；大图里放宽到 0.3
    check(tries([], [pass("设置", region, 0.3)], rects: [region], mp: 2.5), "触发：2.5 百万像素还算不大的图，0.3 的行不算盖住")
    check(!tries([], [pass("设置", region, 0.3)], rects: [region], mp: 2.51), "不触发：超过 2.5 百万像素，0.3 的行算盖住了")
    check(tries([], [pass("设置", rect(0.1, 0.5, 0.05), 0.3)], rects: [region], mp: 20), "触发：大图里也要盖得住（只盖住 25%）")
    // 很小的选区一律补；检测器只在需要时才跑
    check(tries([], [okLine], rects: [region], mp: 0.25), "触发：很小的选区（0.25 百万像素）一律补，哪怕前两遍读得很好")
    check(!tries([], [okLine], rects: [region], mp: 0.2501), "不触发：比 0.25 百万像素大一点就按覆盖比例判断")
    var detectorCalls = 0
    func countingTries(_ chinese: [PassLine]?, _ english: [PassLine]?, mp: Double, chosen: [PassLine], chosenIsChinese: Bool = false, rects: [CGRect] = [region]) -> Bool {
        shouldTryAutomaticLanguage(chineseFirst: chinese, englishFirst: english, chosen: chosen, chosenIsChinese: chosenIsChinese, megapixels: mp, textRects: { detectorCalls += 1; return rects })
    }
    _ = countingTries([], [], mp: 1, chosen: [])
    _ = countingTries([], [okLine], mp: 0.1, chosen: [okLine])
    check(detectorCalls == 0, "检测器：很小的选区、两遍都没读到的图用不着它，实际调用 \(detectorCalls) 次")
    _ = countingTries([], [okLine], mp: 1, chosen: [okLine])
    check(detectorCalls == 1, "检测器：其余情况调用一次，实际 \(detectorCalls) 次")
    // 读出的行大多置信度很低（整页外文被读成乱码）：不看覆盖比例也补。
    // 下面的图文字区域都被盖住（大图里 0.3 的行也算盖住），能触发的只有「低置信度占比」这一条
    func rows(_ confidences: [Float]) -> [PassLine] {
        confidences.enumerated().map { pass("Line\($0.offset)", rect(0.1, 0.1 * Double($0.offset) + 0.1, 0.3), $0.element) }
    }
    func lowShare(_ lines: [PassLine], chosenIsChinese: Bool = false) -> Bool {
        detectorCalls = 0
        let result = countingTries([], lines, mp: 3.34, chosen: lines, chosenIsChinese: chosenIsChinese, rects: lines.map { $0.box })
        return result && detectorCalls == 0   // 触发了，并且是在调检测器之前就定了
    }
    check(lowShare(rows([0.3, 0.3, 0.3, 0.3, 0.3])), "触发：5 行都是 0.3 的乱码（大图里也盖得住）：不用检测器就补")
    check(lowShare(rows([0.3, 0.3, 0.3, 1])), "触发：4 行里 3 行不到 0.5（占 0.75；正好 4 行就够）")
    check(lowShare(rows([0.3, 0.3, 0.3, 1, 1])), "触发：5 行里 3 行不到 0.5（占 0.6，正好够）")
    check(lowShare(rows([0.3, 0.49, 0.3, 1, 1])), "触发：0.49 也算低")
    check(!lowShare(rows([0.3, 0.3, 1, 1])) && !countingTries([], rows([0.3, 0.3, 1, 1]), mp: 3.34, chosen: rows([0.3, 0.3, 1, 1]), rects: rows([0.3, 0.3, 1, 1]).map { $0.box }), "不触发：4 行里 2 行不到 0.5（占 0.5）")
    check(!countingTries([], rows([0.3, 0.3, 0.3]), mp: 3.34, chosen: rows([0.3, 0.3, 0.3]), rects: rows([0.3, 0.3, 0.3]).map { $0.box }), "不触发：只有 3 行乱码，不够 4 行（大图里 0.3 的行算盖住了）")
    check(!countingTries([], rows([0.5, 0.5, 0.5, 0.5, 0.5]), mp: 3.34, chosen: rows([0.5, 0.5, 0.5, 0.5, 0.5]), rects: rows([0.5, 0.5, 0.5, 0.5, 0.5]).map { $0.box }), "不触发：置信度正好 0.5 的行不算「低」")
    check(!countingTries([], rows([0.3, 0.3, 0.3, 0.3, 0.3]), mp: 3.34, chosen: rows([0.3, 0.3, 0.3, 0.3, 0.3]), chosenIsChinese: true, rects: rows([0.3, 0.3, 0.3, 0.3, 0.3]).map { $0.box }),
          "不触发：用的是中文优先那遍时不看这一条（带表情的中文菜单行行都是 0.3）")
    let mixed = rows([0.3, 0.3, 0.3, 0.3, 0.3]) + [pass("08:30 2026/10/31", rect(0.1, 0.8, 0.3), 1)]
    detectorCalls = 0
    check(countingTries([], mixed, mp: 0.84, chosen: mixed, rects: []) && detectorCalls == 0, "触发：5 行乱码 + 1 行置信度 1 的日期（检测器 0 块、最高置信度 1 也挡不住）：补")
    // 时间预算
    check(canAffordAutomaticPass(firstPassSeconds: 0) && canAffordAutomaticPass(firstPassSeconds: 14.99) && !canAffordAutomaticPass(firstPassSeconds: 15), "时间预算：前两遍用了 15 秒以上就不补第三遍")
    check(finishesWithin(2) { }, "期限：很快跑完的活在期限内")
    let waitStarted = Date()
    check(!finishesWithin(0.05) { Thread.sleep(forTimeInterval: 0.6) } && Date().timeIntervalSince(waitStarted) < 0.4, "期限：超过期限就放手，不等它跑完（用了 \(Date().timeIntervalSince(waitStarted)) 秒）")

    // 坐标换算、选区裁剪与冻结视图朝向自检
    check(
        cocoaToTopLeftRect(CGRect(x: 0, y: 0, width: 1920, height: 1080), primaryHeight: 1080)
            == CGRect(x: 0, y: 0, width: 1920, height: 1080),
        "cocoaToTopLeftRect：主屏原样"
    )
    check(
        cocoaToTopLeftRect(CGRect(x: 1920, y: 200, width: 2560, height: 1440), primaryHeight: 1080)
            == CGRect(x: 1920, y: -560, width: 2560, height: 1440),
        "cocoaToTopLeftRect：右侧高于主屏的副屏，top-left y 应为负"
    )
    check(
        cocoaToTopLeftRect(CGRect(x: 0, y: -900, width: 1440, height: 900), primaryHeight: 1080)
            == CGRect(x: 0, y: 1080, width: 1440, height: 900),
        "cocoaToTopLeftRect：主屏正下方副屏"
    )

    let primaryScreen = CGRect(x: 0, y: 0, width: 1440, height: 900)
    // 1x、2x 与缩放屏（如 1680×1050 逻辑配 3360×2100 / 2880×1800 物理像素）下，四个拖动方向与越界夹紧
    let s1 = computeSelection(start: CGPoint(x: 100, y: 200), end: CGPoint(x: 400, y: 360), screenTopLeft: primaryScreen, imageWidth: 2880, imageHeight: 1800)
    check(s1 != nil && s1!.x == 100 && s1!.y == 200 && s1!.w == 300 && s1!.h == 160 && s1!.scale == 2.0
        && s1!.cropRect == CGRect(x: 200, y: 400, width: 600, height: 320),
        "computeSelection：2x 正向拖动像素与逻辑完全对齐")
    let s2 = computeSelection(start: CGPoint(x: 400, y: 360), end: CGPoint(x: 100, y: 200), screenTopLeft: primaryScreen, imageWidth: 2880, imageHeight: 1800)
    check(s2 == s1, "computeSelection：右下往左上反向拖动结果一致")
    let s3 = computeSelection(start: CGPoint(x: 100, y: 360), end: CGPoint(x: 400, y: 200), screenTopLeft: primaryScreen, imageWidth: 1440, imageHeight: 900)
    check(s3 != nil && s3!.x == 100 && s3!.y == 200 && s3!.w == 300 && s3!.h == 160 && s3!.scale == 1.0
        && s3!.cropRect == CGRect(x: 100, y: 200, width: 300, height: 160),
        "computeSelection：左下往右上拖动 1x 对齐")
    let sScaled = computeSelection(start: CGPoint(x: 100.3, y: 50.7), end: CGPoint(x: 320.6, y: 180.2), screenTopLeft: CGRect(x: 0, y: 0, width: 1680, height: 1050), imageWidth: 2880, imageHeight: 1800)
    check(sScaled != nil && abs(sScaled!.w * sScaled!.scale - Double(sScaled!.cropRect.width)) < 1e-6
        && abs(sScaled!.h * sScaled!.scale - Double(sScaled!.cropRect.height)) < 1e-6,
        "computeSelection：非整数缩放（2880/1680）下 逻辑尺寸×scale 仍精确等于裁剪像素")
    let sClamped = computeSelection(start: CGPoint(x: -40, y: -20), end: CGPoint(x: 1500, y: 950), screenTopLeft: CGRect(x: 100, y: -50, width: 1440, height: 900), imageWidth: 1440, imageHeight: 900)
    check(sClamped != nil && sClamped!.x == 100 && sClamped!.y == -50 && sClamped!.w == 1440 && sClamped!.h == 900
        && sClamped!.cropRect == CGRect(x: 0, y: 0, width: 1440, height: 900)
        && sClamped!.bounds == [100, -50, 1540, 850],
        "computeSelection：越界拖动夹回当前屏且保留全局偏移")
    check(computeSelection(start: CGPoint(x: 200, y: 200), end: CGPoint(x: 205, y: 204), screenTopLeft: primaryScreen, imageWidth: 2880, imageHeight: 1800) == nil,
        "computeSelection：单击 / 小于 12pt 必须拒绝")
    check(computeSelection(start: CGPoint(x: 200, y: 200), end: CGPoint(x: 300, y: 211), screenTopLeft: primaryScreen, imageWidth: 2880, imageHeight: 1800) == nil,
        "computeSelection：单边小于 12pt 的细条必须拒绝")

    // CGImage.cropping(to:) 与翻转视图绘制方向自检：上红 (255,0,0) 下蓝 (0,0,255)
    if let space = CGColorSpace(name: CGColorSpace.sRGB),
       let ctx = CGContext(
        data: nil, width: 40, height: 40, bitsPerComponent: 8, bytesPerRow: 0, space: space,
        bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue
       ) {
        // CGContext 原点在左下：y 20..40 是上半（红），y 0..20 是下半（蓝）
        ctx.setFillColor(red: 1, green: 0, blue: 0, alpha: 1)
        ctx.fill(CGRect(x: 0, y: 20, width: 40, height: 20))
        ctx.setFillColor(red: 0, green: 0, blue: 1, alpha: 1)
        ctx.fill(CGRect(x: 0, y: 0, width: 40, height: 20))
        if let testCG = ctx.makeImage(),
           let topHalf = testCG.cropping(to: CGRect(x: 0, y: 0, width: 40, height: 20)),
           let bottomHalf = testCG.cropping(to: CGRect(x: 0, y: 20, width: 40, height: 20)),
           let topRaster = Raster(cgImage: topHalf),
           let bottomRaster = Raster(cgImage: bottomHalf) {
            let (tr, _, tb) = topRaster.rgb(20, 10)
            let (br, _, bb) = bottomRaster.rgb(20, 10)
            check(tr > 200 && tb < 50 && br < 50 && bb > 200,
                  "CGImage.cropping(to:)：顶上裁剪应为红、底下裁剪应为蓝，实际 top=(\(tr),\(tb)) bottom=(\(br),\(bb))")
        } else {
            check(false, "无法构造 CGImage 裁剪方向自检图")
        }
        // 直接实例化真实 FrozenSelectionView 并通过 AppKit cacheDisplay 渲染，确认屏幕显示朝向正确（顶部红、底部蓝）
        if let space2 = CGColorSpace(name: CGColorSpace.sRGB),
           let ctx2 = CGContext(
            data: nil, width: 200, height: 200, bitsPerComponent: 8, bytesPerRow: 0, space: space2,
            bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue
           ) {
            ctx2.setFillColor(red: 1, green: 0, blue: 0, alpha: 1)
            ctx2.fill(CGRect(x: 0, y: 100, width: 200, height: 100))
            ctx2.setFillColor(red: 0, green: 0, blue: 1, alpha: 1)
            ctx2.fill(CGRect(x: 0, y: 0, width: 200, height: 100))
            if let testCG = ctx2.makeImage() {
                let coord = CaptureCoordinator(environment: [:])
                let view = FrozenSelectionView(
                    frame: NSRect(x: 0, y: 0, width: 200, height: 200),
                    cgImage: testCG,
                    screenTopLeft: CGRect(x: 0, y: 0, width: 200, height: 200),
                    coordinator: coord
                )
                if let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds) {
                    view.cacheDisplay(in: view.bounds, to: rep)
                    if let renderedCG = rep.cgImage, let renderedRaster = Raster(cgImage: renderedCG) {
                        let (topR, _, topB) = renderedRaster.rgb(5, 5)
                        let (botR, _, botB) = renderedRaster.rgb(5, renderedRaster.height - 6)
                        check(topR > 150 && topB < 20 && botR < 20 && botB > 150,
                              "FrozenSelectionView 实际绘制朝向：顶部必须偏红、底部必须偏蓝，实际 top=(\(topR),\(topB)) bottom=(\(botR),\(botB))")
                    } else {
                        check(false, "FrozenSelectionView 无法读回位图")
                    }
                } else {
                    check(false, "FrozenSelectionView 无法创建缓存位图")
                }
            }
        }
    }

    check(bannerTopY(topSafeInset: 0) == 20, "刘海安全区为 0 时顶部提示条应位于 y=20")
    check(bannerTopY(topSafeInset: 37) == 47, "刘海安全区为 37 时顶部提示条应下移到 y=47 避开刘海")
    check(bannerTopY(topSafeInset: 32) == 42, "刘海安全区为 32 时顶部提示条应下移到 y=42")

    // writePNG -> loadCGImage 往返尺寸与像素自检
    if let space = CGColorSpace(name: CGColorSpace.sRGB),
       let ctx = CGContext(
        data: nil, width: 16, height: 12, bitsPerComponent: 8, bytesPerRow: 0, space: space,
        bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue
       ) {
        ctx.setFillColor(red: 0.1, green: 0.8, blue: 0.2, alpha: 1)
        ctx.fill(CGRect(x: 0, y: 0, width: 16, height: 12))
        let tmpUrl = FileManager.default.temporaryDirectory.appendingPathComponent("sense-selftest-\(UUID().uuidString).png")
        defer { try? FileManager.default.removeItem(at: tmpUrl) }
        if let cg = ctx.makeImage(), writePNG(cgImage: cg, to: tmpUrl), let loaded = loadCGImage(fromFile: tmpUrl.path),
           let raster = Raster(cgImage: loaded) {
            let (r, g, b) = raster.rgb(8, 6)
            check(loaded.width == 16 && loaded.height == 12 && g > 180 && r < 40 && b < 80,
                  "writePNG 写盘再读回像素应保真，实际 \(loaded.width)x\(loaded.height) rgb=(\(r),\(g),\(b))")
        } else {
            check(false, "writePNG 自检读写失败")
        }
    }

    // 窗口自动预选：候选过滤、Z 序顶层命中、跨屏裁剪、单击确认与自由拖框互不干扰自检
    let rawWindows: [[String: Any]] = [
        // 0: MenuBar / Control Center 高层级应过滤
        ["kCGWindowNumber": 100, "kCGWindowOwnerPID": 10, "kCGWindowOwnerName": "Control Center", "kCGWindowLayer": 25, "kCGWindowAlpha": 1.0, "kCGWindowBounds": ["X": 0.0, "Y": 0.0, "Width": 1440.0, "Height": 30.0]],
        // 1: Dock 全屏容器 layer=20 必须过滤，否则会吞掉整块桌面
        ["kCGWindowNumber": 101, "kCGWindowOwnerPID": 11, "kCGWindowOwnerName": "Dock", "kCGWindowLayer": 20, "kCGWindowAlpha": 1.0, "kCGWindowBounds": ["X": 0.0, "Y": 0.0, "Width": 1440.0, "Height": 900.0]],
        // 2: 自身或父进程 SENSE 隐藏中的窗口必须排除
        ["kCGWindowNumber": 102, "kCGWindowOwnerPID": 999, "kCGWindowOwnerName": "SENSE", "kCGWindowLayer": 0, "kCGWindowAlpha": 1.0, "kCGWindowBounds": ["X": 100.0, "Y": 100.0, "Width": 680.0, "Height": 520.0]],
        // 3: 透明幽灵窗 alpha=0 必须过滤
        ["kCGWindowNumber": 103, "kCGWindowOwnerPID": 12, "kCGWindowOwnerName": "GhostApp", "kCGWindowLayer": 0, "kCGWindowAlpha": 0.0, "kCGWindowBounds": ["X": 0.0, "Y": 0.0, "Width": 1440.0, "Height": 900.0]],
        // 4: 极小悬浮条 (<24pt) 过滤
        ["kCGWindowNumber": 104, "kCGWindowOwnerPID": 13, "kCGWindowOwnerName": "TinyHelper", "kCGWindowLayer": 3, "kCGWindowAlpha": 1.0, "kCGWindowBounds": ["X": 300.0, "Y": 200.0, "Width": 16.0, "Height": 16.0]],
        // 5: 上层软件窗口 A (DingTalk)
        ["kCGWindowNumber": 105, "kCGWindowOwnerPID": 20, "kCGWindowOwnerName": "DingTalk", "kCGWindowLayer": 0, "kCGWindowAlpha": 1.0, "kCGWindowBounds": ["X": 200.0, "Y": 120.0, "Width": 500.0, "Height": 400.0]],
        // 6: 下层软件窗口 B (Chrome，与 A 部分重叠，右侧 700..1100 露在外面)
        ["kCGWindowNumber": 106, "kCGWindowOwnerPID": 21, "kCGWindowOwnerName": "Google Chrome", "kCGWindowLayer": 0, "kCGWindowAlpha": 1.0, "kCGWindowBounds": ["X": 350.0, "Y": 80.0, "Width": 750.0, "Height": 600.0]],
        // 7: 跨主副屏的窗口 C (x=-300..250，落在左副屏与主屏交界)
        ["kCGWindowNumber": 107, "kCGWindowOwnerPID": 22, "kCGWindowOwnerName": "Terminal", "kCGWindowLayer": 0, "kCGWindowAlpha": 1.0, "kCGWindowBounds": ["X": -300.0, "Y": 600.0, "Width": 550.0, "Height": 240.0]],
        // 8: 桌面小组件 layer < 0 必须过滤
        ["kCGWindowNumber": 108, "kCGWindowOwnerPID": 23, "kCGWindowOwnerName": "Notification Center", "kCGWindowLayer": -2147483601, "kCGWindowAlpha": 1.0, "kCGWindowBounds": ["X": 20.0, "Y": 40.0, "Width": 360.0, "Height": 180.0]],
    ]
    let candidates = parseCandidateWindows(from: rawWindows, excludingPIDs: [999])
    check(candidates.map(\.windowID) == [105, 106, 107],
          "parseCandidateWindows：应仅保留有效软件窗口 Z 序 [105,106,107]，实际 \(candidates.map(\.windowID))")
    check(pickHoveredWindowRect(globalPoint: CGPoint(x: 400, y: 250), candidates: candidates, screenTopLeft: primaryScreen)
          == CGRect(x: 200, y: 120, width: 500, height: 400),
          "pickHoveredWindowRect：重叠区域应命中上层窗口 A")
    check(pickHoveredWindowRect(globalPoint: CGPoint(x: 850, y: 250), candidates: candidates, screenTopLeft: primaryScreen)
          == CGRect(x: 350, y: 80, width: 750, height: 600),
          "pickHoveredWindowRect：移到未遮挡区域应切换预选到窗口 B")
    check(pickHoveredWindowRect(globalPoint: CGPoint(x: 60, y: 60), candidates: candidates, screenTopLeft: primaryScreen) == nil,
          "pickHoveredWindowRect：桌面空白或小组件区域不预选窗口")
    check(pickHoveredWindowRect(globalPoint: CGPoint(x: 100, y: 700), candidates: candidates, screenTopLeft: primaryScreen)
          == CGRect(x: 0, y: 600, width: 250, height: 240),
          "pickHoveredWindowRect：跨屏窗口在主屏侧应裁剪为当前屏可见局部矩形 (0,600,250,240)")
    let leftSecondary = CGRect(x: -1440, y: 0, width: 1440, height: 900)
    check(pickHoveredWindowRect(globalPoint: CGPoint(x: -100, y: 700), candidates: candidates, screenTopLeft: leftSecondary)
          == CGRect(x: 1140, y: 600, width: 300, height: 240),
          "pickHoveredWindowRect：跨屏窗口在左副屏侧应换算为副屏局部矩形 (1140,600,300,240)")
    check(cocoaPointToTopLeft(CGPoint(x: 320, y: 650), primaryHeight: 900) == CGPoint(x: 320, y: 250),
          "cocoaPointToTopLeft：主屏左下坐标应精确转为顶左坐标")

    let winARect = CGRect(x: 200, y: 120, width: 500, height: 400)
    check(resolvePointerRelease(
        start: CGPoint(x: 300, y: 220),
        end: CGPoint(x: 302, y: 221.5),
        exceededDragSlop: false,
        lockedHoverRect: winARect
    ) == .selectPreselected(winARect),
    "resolvePointerRelease：单击（含 <4pt 手抖）应将预选窗口转为选定状态")
    check(resolvePointerRelease(
        start: CGPoint(x: 300, y: 220),
        end: CGPoint(x: 420, y: 310),
        exceededDragSlop: true,
        lockedHoverRect: winARect
    ) == .selectCustom(start: CGPoint(x: 300, y: 220), end: CGPoint(x: 420, y: 310)),
    "resolvePointerRelease：按下拖动 >=4pt 应走自由框选，不受窗口预选影响")
    check(resolvePointerRelease(
        start: CGPoint(x: 300, y: 220),
        end: CGPoint(x: 301, y: 221),
        exceededDragSlop: true,
        lockedHoverRect: winARect
    ) == .selectCustom(start: CGPoint(x: 300, y: 220), end: CGPoint(x: 301, y: 221)),
    "resolvePointerRelease：曾拖出阈值又拖回原点的放弃手势不得误变成选中整扇窗口")
    check(resolvePointerRelease(
        start: CGPoint(x: 50, y: 50),
        end: CGPoint(x: 50, y: 50),
        exceededDragSlop: false,
        lockedHoverRect: nil
    ) == .stayInSelection,
    "resolvePointerRelease：桌面空白处单击应留在截图态继续预选/框选")

    // FrozenSelectionView 预选窗口高亮绘制自检：预选框内保持 100% 原图亮度，框外压暗
    if let spacePre = CGColorSpace(name: CGColorSpace.sRGB),
       let ctxPre = CGContext(
        data: nil, width: 200, height: 200, bitsPerComponent: 8, bytesPerRow: 0, space: spacePre,
        bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue
       ) {
        ctxPre.setFillColor(red: 0.9, green: 0.9, blue: 0.9, alpha: 1)
        ctxPre.fill(CGRect(x: 0, y: 0, width: 200, height: 200))
        if let whiteCG = ctxPre.makeImage() {
            let coord = CaptureCoordinator(environment: [:])
            let view = FrozenSelectionView(
                frame: NSRect(x: 0, y: 0, width: 200, height: 200),
                cgImage: whiteCG,
                screenTopLeft: CGRect(x: 0, y: 0, width: 200, height: 200),
                coordinator: coord
            )
            view.setHoveredWindowRect(CGRect(x: 40, y: 40, width: 120, height: 100))
            if let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds) {
                view.cacheDisplay(in: view.bounds, to: rep)
                if let rendered = rep.cgImage, let r = Raster(cgImage: rendered) {
                    let (inR, inG, inB) = r.rgb(100, 90)
                    let (outR, outG, outB) = r.rgb(10, 180)
                    check(inR > 215 && inG > 215 && inB > 215 && outR < 170 && outG < 170 && outB < 170,
                          "FrozenSelectionView 窗口预选渲染：窗内应保持高亮 (>215)、窗外应压暗 (<170)，实际 in=(\(inR),\(inG),\(inB)) out=(\(outR),\(outG),\(outB))")
                } else {
                    check(false, "FrozenSelectionView 预选渲染无法读回位图")
                }
            }

            // [P1/P2 回归自检] 多显示器 keyWindow 越界 mouseMoved 不得冲掉副屏预选；无 mouseMoved 直接点空白桌面不得误用陈旧窗口
            let primaryWin = SelectionWindow(
                contentRect: NSRect(x: 0, y: 0, width: 200, height: 200),
                styleMask: [.borderless],
                backing: .buffered,
                defer: true
            )
            primaryWin.contentView = view
            let secondaryWin = SelectionWindow(
                contentRect: NSRect(x: -200, y: 0, width: 200, height: 200),
                styleMask: [.borderless],
                backing: .buffered,
                defer: true
            )
            let secondaryView = FrozenSelectionView(
                frame: NSRect(x: 0, y: 0, width: 200, height: 200),
                cgImage: whiteCG,
                screenTopLeft: CGRect(x: -200, y: 0, width: 200, height: 200),
                coordinator: coord
            )
            secondaryWin.contentView = secondaryView
            coord.windows = [primaryWin, secondaryWin]
            coord.views = [view, secondaryView]
            coord.candidateWindows = [
                CandidateWindow(windowID: 1, ownerPID: 50, layer: 0, alpha: 1.0, bounds: CGRect(x: 0, y: 20, width: 120, height: 100)),
                CandidateWindow(windowID: 2, ownerPID: 51, layer: 0, alpha: 1.0, bounds: CGRect(x: -160, y: 30, width: 120, height: 100)),
            ]
            coord.updateHover(globalPoint: CGPoint(x: -100, y: 60))
            check(secondaryView.hoveredWindowRect == CGRect(x: 40, y: 30, width: 120, height: 100) && view.hoveredWindowRect == nil,
                  "多屏预选初态：左副屏窗口应被预选，主屏应为 nil")
            if let outOfBoundsMove = NSEvent.mouseEvent(
                with: .mouseMoved,
                location: NSPoint(x: -100, y: 140),
                modifierFlags: [],
                timestamp: 0,
                windowNumber: primaryWin.windowNumber,
                context: nil,
                eventNumber: 1,
                clickCount: 0,
                pressure: 0
            ) {
                view.mouseMoved(with: outOfBoundsMove)
            }
            check(secondaryView.hoveredWindowRect == CGRect(x: 40, y: 30, width: 120, height: 100) && view.hoveredWindowRect == nil,
                  "[P1] keyWindow 收到越界 mouseMoved 时不得钳回主屏贴边抢走副屏预选")

            coord.updateHover(globalPoint: CGPoint(x: 60, y: 60))
            check(view.hoveredWindowRect == CGRect(x: 0, y: 20, width: 120, height: 100),
                  "主屏预选：移回主屏窗口应命中 (0,20,120,100)")
            // 不经过 mouseMoved 直接在空白桌面点按 (170, 170)（AppKit winY = 200 - 170 = 30）
            if let jumpDown = NSEvent.mouseEvent(
                with: .leftMouseDown,
                location: NSPoint(x: 170, y: 30),
                modifierFlags: [],
                timestamp: 0,
                windowNumber: primaryWin.windowNumber,
                context: nil,
                eventNumber: 2,
                clickCount: 1,
                pressure: 1.0
            ), let jumpUp = NSEvent.mouseEvent(
                with: .leftMouseUp,
                location: NSPoint(x: 170, y: 30),
                modifierFlags: [],
                timestamp: 0.01,
                windowNumber: primaryWin.windowNumber,
                context: nil,
                eventNumber: 3,
                clickCount: 1,
                pressure: 0
            ) {
                view.mouseDown(with: jumpDown)
                check(view.hoveredWindowRect == nil,
                      "[P2] 空白桌面跳点 mouseDown 应立即清空陈旧 hoveredWindowRect，不得回退旧窗口")
                view.mouseUp(with: jumpUp)
                check(view.hoveredWindowRect == nil,
                      "[P2] 空白桌面跳点松手后应留在截图态且预选为 nil")
            }
        }
    }

    // 大图分带切分、空白栏缝识别、跨区去重合并与漏检集群扫描自检
    if let marginRaster = makeImage(
        width: 1600,
        height: 1000,
        bg: (255, 255, 255),
        rects: [
            (PixelRect(x: 400, y: 200, w: 600, h: 400), (20, 20, 20)),
        ]
    ) {
        let trimmed = trimMargins(marginRaster, in: PixelRect(x: 0, y: 0, w: 1600, h: 1000), pad: 32)
        check(trimmed == PixelRect(x: 368, y: 168, w: 664, h: 464),
              "trimMargins：应裁掉四周纯白边距并保留 32px 安全留白，实际 \(trimmed)")
        let plannedTrim = planOcrRegions(width: 1600, height: 1000, raster: marginRaster)
        check(plannedTrim.count == 1 && plannedTrim[0].crop == trimmed,
              "planOcrRegions：裁完边距落入 1280×820 内时应合并为单区，实际 count=\(plannedTrim.count)")
    } else {
        check(false, "无法构造 trimMargins 自检图")
    }

    // [P2-3] trimMargins：pad=0 不得多裁边界 1px，且大图奇数像素 1px 细竖笔绝不跳过
    if let thinRaster = makeImage(
        width: 1400,
        height: 400,
        bg: (255, 255, 255),
        rects: [
            (PixelRect(x: 0, y: 150, w: 1, h: 20), (20, 20, 20)),
            (PixelRect(x: 1301, y: 150, w: 1, h: 20), (20, 20, 20)),
        ]
    ) {
        let exactTrim = trimMargins(thinRaster, in: PixelRect(x: 0, y: 0, w: 1400, h: 400), pad: 0)
        check(exactTrim == PixelRect(x: 0, y: 150, w: 1302, h: 20),
              "[P2-3] trimMargins(pad=0)：必须完整保留左缘 x=0 与奇数位 x=1301 的 1px 细笔，实际 \(exactTrim)")
    }

    // [P3-3] 异色纯色顶栏（深蓝标题栏 + 白色正文与左右白边）不应污染左右锚色，左右白边必须正常裁掉
    if let coloredTopRaster = makeImage(
        width: 1600,
        height: 1000,
        bg: (255, 255, 255),
        rects: [
            (PixelRect(x: 0, y: 0, w: 1600, h: 48), (20, 45, 95)),
            (PixelRect(x: 420, y: 120, w: 760, h: 600), (30, 30, 30)),
        ]
    ) {
        let trimmedColored = trimMargins(coloredTopRaster, in: PixelRect(x: 0, y: 0, w: 1600, h: 1000), pad: 32)
        check(trimmedColored.x == 388 && trimmedColored.w == 824 && trimmedColored.y >= 16,
              "[P3-3] trimMargins：异色顶栏下正文左右白边必须正常裁掉，实际 \(trimmedColored)")
    }

    if let blankRaster = makeImage(width: 1600, height: 1000, bg: (240, 240, 240), rects: []) {
        let trimmedBlank = trimMargins(blankRaster, in: PixelRect(x: 0, y: 0, w: 1600, h: 1000), pad: 32)
        check(trimmedBlank == PixelRect(x: 0, y: 0, w: 1600, h: 1000),
              "trimMargins：全纯色图应安全返回整图矩形，实际 \(trimmedBlank)")
    }

    // findVerticalGutter：双栏文本中间有 100px 空白栏缝（含 2px 横分隔线）必须切在栏缝中心，且重叠不越缝
    var twoColRects: [(PixelRect, (Int, Int, Int))] = [
        // 穿过双栏的 2px 横分隔线（允许横线存在，不阻塞栏缝识别）
        (PixelRect(x: 0, y: 40, w: 1800, h: 2), (180, 180, 180)),
    ]
    for rowY in stride(from: 80, to: 820, by: 36) {
        for x in stride(from: 60, to: 830, by: 10) {
            twoColRects.append((PixelRect(x: x, y: rowY, w: 4, h: 16), (30, 30, 30)))
        }
        for x in stride(from: 950, to: 1740, by: 10) {
            twoColRects.append((PixelRect(x: x, y: rowY, w: 4, h: 16), (30, 30, 30)))
        }
    }
    if let twoColRaster = makeImage(
        width: 1800,
        height: 900,
        bg: (255, 255, 255),
        rects: twoColRects
    ) {
        let gutter = findVerticalGutter(twoColRaster, in: PixelRect(x: 0, y: 0, w: 1800, h: 900))
        check(gutter != nil && gutter!.mid >= 850 && gutter!.mid <= 930,
              "findVerticalGutter：双栏空白缝应切在 850..930 内，实际 \(String(describing: gutter))")
        let twoColRegions = planOcrRegions(width: 1800, height: 900, raster: twoColRaster)
        let leftPane = twoColRegions.first(where: { !$0.cutsLeft && $0.cutsRight })
        let rightPane = twoColRegions.first(where: { $0.cutsLeft && !$0.cutsRight })
        check(leftPane != nil && rightPane != nil
              && (leftPane!.crop.right - rightPane!.crop.x) == bandedOcrGutterOverlapHalf * 2
              && leftPane!.crop.right <= gutter!.end && rightPane!.crop.x >= gutter!.start,
              "[P2-2] planOcrRegions：宽栏缝水平重叠必须落在真实空白缝内")
    } else {
        check(false, "无法构造双栏栏缝自检图")
    }

    // [P2-2] 32px 窄栏缝：左右裁剪区必须严格落在空白栏缝内，绝不越缝切入邻栏正文
    var narrowGutterRects: [(PixelRect, (Int, Int, Int))] = []
    for rowY in stride(from: 80, to: 820, by: 36) {
        for x in stride(from: 60, to: 880, by: 10) {
            narrowGutterRects.append((PixelRect(x: x, y: rowY, w: 4, h: 16), (30, 30, 30)))
        }
        for x in stride(from: 916, to: 1740, by: 10) {
            narrowGutterRects.append((PixelRect(x: x, y: rowY, w: 4, h: 16), (30, 30, 30)))
        }
    }
    if let narrowGutterRaster = makeImage(width: 1800, height: 900, bg: (255, 255, 255), rects: narrowGutterRects) {
        let ng = findVerticalGutter(narrowGutterRaster, in: PixelRect(x: 0, y: 0, w: 1800, h: 900))
        let ngRegions = planOcrRegions(width: 1800, height: 900, raster: narrowGutterRaster)
        let lp = ngRegions.first(where: { !$0.cutsLeft && $0.cutsRight })
        let rp = ngRegions.first(where: { $0.cutsLeft && !$0.cutsRight })
        check(ng != nil && lp != nil && rp != nil && lp!.crop.right <= ng!.end && rp!.crop.x >= ng!.start,
              "[P2-2] 窄栏缝(32px)切分边界不得越出空白缝切入邻栏，gutter=\(String(describing: ng)) lpRight=\(String(describing: lp?.crop.right)) rpX=\(String(describing: rp?.crop.x))")
    }

    // [P1-2] 仅左侧有内容右侧大片留白、或中间被粗实心横条穿过时，findVerticalGutter 不得误拆
    var leftOnlyRects: [(PixelRect, (Int, Int, Int))] = [
        (PixelRect(x: 0, y: 0, w: 1800, h: 4), (40, 40, 40)),
    ]
    for rowY in stride(from: 80, to: 820, by: 36) {
        for x in stride(from: 60, to: 620, by: 10) {
            leftOnlyRects.append((PixelRect(x: x, y: rowY, w: 4, h: 16), (30, 30, 30)))
        }
    }
    if let leftOnlyRaster = makeImage(width: 1800, height: 900, bg: (255, 255, 255), rects: leftOnlyRects) {
        check(findVerticalGutter(leftOnlyRaster, in: PixelRect(x: 0, y: 0, w: 1800, h: 900)) == nil,
              "[P1-2] 单栏页右侧大片纯空白不得被误拆成第二栏")
    }
    if let solidBarRaster = makeImage(width: 1800, height: 900, bg: (255, 255, 255), rects: twoColRects + [
        (PixelRect(x: 100, y: 400, w: 1600, h: 12), (25, 25, 25)),
    ]) {
        check(findVerticalGutter(solidBarRaster, in: PixelRect(x: 0, y: 0, w: 1800, h: 900)) == nil,
              "[P1-2] 被 12px 实心横幅/粗笔画横穿的画面不得在实心内部误切纵缝")
    }

    if let wideTextRaster = makeImage(
        width: 1800,
        height: 900,
        bg: (255, 255, 255),
        rects: [
            // 模拟横跨整页中部的连续字符笔画（每 12px 一个 6px×16px 笔画，空隙只有 6px < 24px）
            (PixelRect(x: 0, y: 0, w: 1800, h: 4), (40, 40, 40)),
        ] + stride(from: 60, to: 1740, by: 12).map { x in
            (PixelRect(x: x, y: 420, w: 6, h: 16), (20, 20, 20))
        }
    ) {
        let split = findVerticalGutter(wideTextRaster, in: PixelRect(x: 0, y: 0, w: 1800, h: 900))
        check(split == nil,
              "findVerticalGutter：连续横排正文行上绝不能把词间空隙误切成栏缝，实际 \(String(describing: split))")
    } else {
        check(false, "无法构造连续正文防误切自检图")
    }

    // planOcrRegions：[P0-1] 4K 无纵缝单栏保持整幅基线（绝不切全景细长带）；[P1-2] 窄超高图放开 5 带硬顶；宽超高图控宽高比 <= 2.3
    let smallPlan = planOcrRegions(width: 1100, height: 780, raster: nil)
    check(smallPlan.count == 1 && smallPlan[0].crop == PixelRect(x: 0, y: 0, w: 1100, h: 780),
          "planOcrRegions：1280×820 以内必须走单区直出")
    let uhdPlan = planOcrRegions(width: 3840, height: 2160, raster: nil)
    check(uhdPlan.count == 1 && uhdPlan[0].crop == PixelRect(x: 0, y: 0, w: 3840, h: 2160),
          "[P0-1] planOcrRegions：4K 无纵缝单栏阶段一必须保持整幅基线防全景横带召回暴跌，实际 count=\(uhdPlan.count)")
    let tallNarrowPlan = planOcrRegions(width: 1400, height: 6000, raster: nil)
    check(tallNarrowPlan.count >= 6 && tallNarrowPlan.count <= bandedOcrMaxRegions,
          "[P1-2] planOcrRegions：1400×6000 超高单栏必须突破 5 带封顶，实际 \(tallNarrowPlan.count)")
    if tallNarrowPlan.count >= 2 {
        let overlap = tallNarrowPlan[0].crop.bottom - tallNarrowPlan[1].crop.y
        check(overlap == bandedOcrOverlapHalf * 2 && !tallNarrowPlan[0].cutsTop && tallNarrowPlan[0].cutsBottom && tallNarrowPlan[1].cutsTop,
              "planOcrRegions：相邻横带应重叠 \(bandedOcrOverlapHalf * 2)px 且切边标记准确，实际 overlap=\(overlap)")
    }
    let tallWidePlan = planOcrRegions(width: 2560, height: 5000, raster: nil)
    check(tallWidePlan.count >= 3 && tallWidePlan.allSatisfy({ Double($0.crop.w) / Double($0.crop.h) <= 2.3 }),
          "[P0-1] planOcrRegions：超宽长截屏分段后每带宽高比必须 <= 2.3，实际 \(tallWidePlan.map(\.crop))")

    // mergeRegionLines：丢弃贴内切边残片，优先保留完好版本并按重叠去重；[P2-4] 低置信完整长行不被高置信短片段吞掉 + 交错拆行拼接去重
    func cand(_ text: String, x: Double, y: Double, w: Double, h: Double, conf: Float, margin: Double, owner: Bool) -> RegionCandidate {
        RegionCandidate(
            line: OcrCandidateLine(
                text: text,
                normalizedBox: CGRect(x: x / 1000, y: 1 - (y + h) / 1000, width: w / 1000, height: h / 1000),
                x: x, y: y, w: w, h: h, confidence: conf, words: []
            ),
            interiorMargin: margin,
            isOwner: owner
        )
    }
    let mergedLines = mergeRegionLines([
        cand("clipped sliver", x: 50, y: 400, w: 200, h: 20, conf: 1.0, margin: 1.0, owner: true),
        cand("complete line at seam", x: 50, y: 400, w: 300, h: 20, conf: 0.9, margin: 48.0, owner: false),
        cand("duplicate lower conf", x: 52, y: 401, w: 295, h: 20, conf: 0.5, margin: 40.0, owner: true),
        cand("top line", x: 50, y: 80, w: 260, h: 20, conf: 1.0, margin: Double.greatestFiniteMagnitude, owner: true),
    ])
    check(mergedLines.map(\.text) == ["top line", "complete line at seam"],
          "mergeRegionLines：应丢弃切边残片与重叠副本并按阅读序输出，实际 \(mergedLines.map(\.text))")

    let fragmentVsFull = mergeRegionLines([
        cand("Thanks, that helps.", x: 100, y: 200, w: 220, h: 20, conf: 1.0, margin: 48.0, owner: true),
        cand("Thanks, that helps. Here are ideas tailored to two girls.", x: 100, y: 200, w: 780, h: 20, conf: 0.5, margin: 48.0, owner: false),
    ])
    check(fragmentVsFull.map(\.text) == ["Thanks, that helps. Here are ideas tailored to two girls."],
          "[P1-3] mergeRegionLines：conf=1.0 的短片段不得吞掉 conf=0.5 的完整长行，实际 \(fragmentVsFull.map(\.text))")

    let lowConfFullVsHighConfFrag = mergeRegionLines([
        cand("设置选项", x: 100, y: 260, w: 140, h: 22, conf: 0.5, margin: 48.0, owner: true),
        cand("⚙ 设置选项与隐私安全偏好", x: 90, y: 260, w: 420, h: 22, conf: 0.3, margin: 48.0, owner: false),
    ])
    check(lowConfFullVsHighConfFrag.map(\.text) == ["⚙ 设置选项与隐私安全偏好"],
          "[P2-4] mergeRegionLines：conf=0.5 的短片段不得吞掉 conf=0.3 的完整长行，实际 \(lowConfFullVsHighConfFrag.map(\.text))")

    let staggeredStitch = mergeRegionLines([
        cand("Thanks, that helps. Here are ideas", x: 100, y: 320, w: 440, h: 20, conf: 0.9, margin: 48.0, owner: true),
        cand("Here are ideas tailored to two girls.", x: 360, y: 320, w: 640, h: 20, conf: 0.9, margin: 48.0, owner: false),
    ], fullWidth: 1200, fullHeight: 800)
    check(staggeredStitch.map(\.text) == ["Thanks, that helps. Here are ideas tailored to two girls."],
          "[P2-4] mergeRegionLines：交错重叠拆行应无重复拼接，实际 \(staggeredStitch.map(\.text))")

    let zhTileStitch = stitchHorizontalLines([
        cand("截屏翻译可以直接识别整段中文并原位", x: 80, y: 120, w: 600, h: 22, conf: 0.9, margin: 48.0, owner: true).line,
        cand("识别整段中文并原位替换显示在屏幕上", x: 460, y: 120, w: 620, h: 22, conf: 0.9, margin: 48.0, owner: false).line,
    ], fullWidth: 1600, fullHeight: 600, allowGeometricFallback: true)
    check(zhTileStitch.map(\.text) == ["截屏翻译可以直接识别整段中文并原位替换显示在屏幕上"]
          && zhTileStitch[0].words.count == 1 && zhTileStitch[0].words[0].w <= 1020,
          "[P1-2/P2-1] stitchHorizontalLines：中文跨缝水平瓦片必须无重复拼接且单词框宽精确，实际 \(zhTileStitch)")

    // [R2-P1-2] 跨水平瓦片接缝但右段伸出 < 342px（hOv/minW = 280/423 = 0.66 >= 0.45）的片段绝不能被 mergeRegionLines 提前吞掉
    let shortTailCrossSeam = mergeRegionLines([
        cand("Complete release verification documentation covering every major screen resolution across modern displays", x: 80, y: 180, w: 1357, h: 20, conf: 0.9, margin: 48.0, owner: true),
        cand("across modern displays and trailing words cleanly.", x: 1157, y: 180, w: 423, h: 20, conf: 0.9, margin: 48.0, owner: false),
    ], fullWidth: 3840, fullHeight: 780, allowGeometricFallback: true)
    check(shortTailCrossSeam.map(\.text) == ["Complete release verification documentation covering every major screen resolution across modern displays and trailing words cleanly."],
          "[R2-P1-2] 跨缝伸出 <342px 的短尾部不得被 mergeRegionLines 吞掉，实际 \(shortTailCrossSeam.map(\.text))")

    // [R2-P2-1] 策略 3 中文无重合兜底：不得输出 left + " " + right 重复 280px 重叠区
    let zhFallbackL = OcrCandidateLine(
        text: "甲乙丙丁戊己庚辛壬癸子丑寅卯",
        normalizedBox: CGRect(x: 0.05, y: 0.5, width: 0.5, height: 0.05),
        x: 80, y: 200, w: 700, h: 22, confidence: 0.8,
        words: [OcrWordBox(text: "甲乙丙丁戊己庚辛壬癸子丑寅卯", x: 80, w: 700)]
    )
    let zhFallbackR = OcrCandidateLine(
        text: "一二三四五六七八九十百千万亿",
        normalizedBox: CGRect(x: 0.35, y: 0.5, width: 0.5, height: 0.05),
        x: 500, y: 200, w: 700, h: 22, confidence: 0.8,
        words: [OcrWordBox(text: "一二三四五六七八九十百千万亿", x: 500, w: 700)]
    )
    let zhFallbackMerged = stitchHorizontalPair(zhFallbackL, zhFallbackR, fullWidth: 1600, fullHeight: 600, allowGeometricFallback: true)
    check(zhFallbackMerged != nil && !zhFallbackMerged!.text.contains(" ") && zhFallbackMerged!.text.count < 24,
          "[R2-P2-1] 策略 3 中文几何兜底不得重复整段重叠区并插空格，实际 \(String(describing: zhFallbackMerged?.text))")

    // [R2-P2-1] 策略 1 单虚词相距 250px 不得凭 k==1 错拼复制重叠区
    let farTheL = OcrCandidateLine(
        text: "alpha beta the",
        normalizedBox: CGRect(x: 0.1, y: 0.5, width: 0.5, height: 0.04),
        x: 100, y: 200, w: 600, h: 20, confidence: 0.9,
        words: [OcrWordBox(text: "alpha", x: 100, w: 80), OcrWordBox(text: "beta", x: 200, w: 80), OcrWordBox(text: "the", x: 640, w: 60)]
    )
    let farTheR = OcrCandidateLine(
        text: "the gamma delta",
        normalizedBox: CGRect(x: 0.25, y: 0.5, width: 0.5, height: 0.04),
        x: 420, y: 200, w: 600, h: 20, confidence: 0.9,
        words: [OcrWordBox(text: "the", x: 420, w: 60), OcrWordBox(text: "gamma", x: 500, w: 90), OcrWordBox(text: "delta", x: 610, w: 90)]
    )
    let farTheMerged = stitchHorizontalPair(farTheL, farTheR, fullWidth: 1600, fullHeight: 600, allowGeometricFallback: false)
    check(farTheMerged == nil,
          "[R2-P2-1] 相距 220px 的两个孤立 'the' 不得在 k==1 下误拼，实际 \(String(describing: farTheMerged?.text))")

    // [R2-P1-3] 阶段一纵带 98% 重叠抖动（行首/行尾各偏 15px 且中段 1 字 OCR 差异）绝不能留下两条重复行
    let jitterDup = mergeRegionLines([
        cand("The quick br0wn fox jumps over the lazy dog across the entire wide line.", x: 100, y: 200, w: 800, h: 20, conf: 0.9, margin: 48.0, owner: true),
        cand("The quick brown fox jumps over the lazy dog across the entire wide line.", x: 115, y: 200, w: 800, h: 20, conf: 1.0, margin: 48.0, owner: false),
    ], fullWidth: 1600, fullHeight: 1200, allowGeometricFallback: false)
    check(jitterDup.count == 1,
          "[R2-P1-3] 98% 重叠抖动重复行必须去重为 1 条，实际 \(jitterDup.map(\.text))")

    // [R2-P1-3] 73% 重叠但因中段差异无法拼合的残留对，也必须经二次去重兜底合并为 1 条
    let residualDup = mergeRegionLines([
        cand("alpha beta br0wn gamma delta epsilon", x: 100, y: 240, w: 500, h: 20, conf: 0.8, margin: 48.0, owner: true),
        cand("beta brown gamma delta epsilon zeta", x: 235, y: 240, w: 500, h: 20, conf: 0.95, margin: 48.0, owner: false),
    ], fullWidth: 1600, fullHeight: 1200, allowGeometricFallback: false)
    check(residualDup.count == 1,
          "[R2-P1-3] 73% 不可拼合残留对必须经二次去重兜底为 1 条，实际 \(residualDup.map(\.text))")

    // [R2-P2-4] 策略 2 中英混排相距 240px 同词不得绕过几何位置检验错拼
    let mixedFarL = OcrCandidateLine(
        text: "中文标题 alpha beta the",
        normalizedBox: CGRect(x: 0.05, y: 0.5, width: 0.4, height: 0.04),
        x: 80, y: 200, w: 600, h: 20, confidence: 0.9,
        words: [OcrWordBox(text: "中文标题", x: 80, w: 120), OcrWordBox(text: "alpha", x: 210, w: 90), OcrWordBox(text: "beta", x: 310, w: 80), OcrWordBox(text: "the", x: 620, w: 60)]
    )
    let mixedFarR = OcrCandidateLine(
        text: "the gamma delta 中文结尾",
        normalizedBox: CGRect(x: 0.25, y: 0.5, width: 0.4, height: 0.04),
        x: 400, y: 200, w: 600, h: 20, confidence: 0.9,
        words: [OcrWordBox(text: "the", x: 400, w: 60), OcrWordBox(text: "gamma", x: 480, w: 90), OcrWordBox(text: "delta", x: 580, w: 90), OcrWordBox(text: "中文结尾", x: 860, w: 140)]
    )
    let mixedFarMerged = stitchHorizontalPair(mixedFarL, mixedFarR, fullWidth: 1600, fullHeight: 600, allowGeometricFallback: false)
    check(mixedFarMerged == nil,
          "[R2-P2-4] 策略 2 不得错拼相距 >200px 的混排同词，实际 \(String(describing: mixedFarMerged?.text))")

    // [R2-P2-4] 策略 3 含空格 CJK 跨 seamX 重叠词框必须走字符比例切分且不得输出重叠双词框
    let spacedCjkL = OcrCandidateLine(
        text: "第一段 甲乙丙丁戊己庚辛壬癸",
        normalizedBox: CGRect(x: 0.05, y: 0.5, width: 0.45, height: 0.04),
        x: 80, y: 200, w: 700, h: 22, confidence: 0.8,
        words: [OcrWordBox(text: "第一段", x: 80, w: 100), OcrWordBox(text: "甲乙丙丁戊己庚辛壬癸", x: 200, w: 580)]
    )
    let spacedCjkR = OcrCandidateLine(
        text: "一二三四五六七八九十 结尾段",
        normalizedBox: CGRect(x: 0.30, y: 0.5, width: 0.45, height: 0.04),
        x: 480, y: 200, w: 700, h: 22, confidence: 0.8,
        words: [OcrWordBox(text: "一二三四五六七八九十", x: 480, w: 580), OcrWordBox(text: "结尾段", x: 1080, w: 100)]
    )
    let spacedCjkMerged = stitchHorizontalPair(spacedCjkL, spacedCjkR, fullWidth: 1600, fullHeight: 600, allowGeometricFallback: true)
    check(spacedCjkMerged != nil && spacedCjkMerged!.words.count == 1 && spacedCjkMerged!.text.count < 24,
          "[R2-P2-4] 策略 3 含空格 CJK 跨缝不得重复重叠区或保留重叠双盒，实际 \(String(describing: spacedCjkMerged))")

    // [R2-P2-5] planOcrRegions：3840×2800 与 1800×821 不切细条，3840×3600 与 1800×1800 每带纵横比严格 <= 2.2
    let p3840x2800 = planOcrRegions(width: 3840, height: 2800, raster: nil)
    check(p3840x2800.count == 1, "[R2-P2-5] 3840×2800 应保持 1 区（防 2.62 细条），实际 \(p3840x2800.count)")
    let p3840x3600 = planOcrRegions(width: 3840, height: 3600, raster: nil)
    check(p3840x3600.count == 2 && p3840x3600.allSatisfy({ Double($0.crop.w) / Double($0.crop.h) <= 2.2 }),
          "[R2-P2-5] 3840×3600 应切 2 带且纵横比 <=2.2，实际 \(p3840x3600.map(\.crop))")
    let p1800x821 = planOcrRegions(width: 1800, height: 821, raster: nil)
    check(p1800x821.count == 1, "[R2-P2-5] 1800×821 应保持 1 区（防 3.80 细条），实际 \(p1800x821.count)")
    let p1800x1200 = planOcrRegions(width: 1800, height: 1200, raster: nil)
    check(p1800x1200.count == 1 && p1800x1200.allSatisfy({ Double($0.crop.w) / Double($0.crop.h) <= 2.2 }),
          "[R3-P2-3] 1800×1200 不得切出 2.71 细条，实际 \(p1800x1200.map(\.crop))")
    let p1600x1200 = planOcrRegions(width: 1600, height: 1200, raster: nil)
    check(p1600x1200.count == 1, "[R3-P2-3] 1600×1200 不得切出 2.41 细条，实际 \(p1600x1200.map(\.crop))")
    let p1800x1600 = planOcrRegions(width: 1800, height: 1600, raster: nil)
    check(p1800x1600.count == 2 && p1800x1600.allSatisfy({ Double($0.crop.w) / Double($0.crop.h) <= 2.2 }),
          "[R3-P2-3] 1800×1600 切 2 带后每带纵横比严格 <=2.2，实际 \(p1800x1600.map(\.crop))")

    // [R3-P2-4] 策略 2 视觉宽度加权：100 ASCII + 12 CJK 重叠 + 100 ASCII 必须无损精确拼出全部 12 汉字
    let ascii100L = String(repeating: "a", count: 100)
    let cjk12 = "甲乙丙丁戊己庚辛壬癸子丑"
    let ascii100R = String(repeating: "b", count: 100)
    let mixWeightL = OcrCandidateLine(
        text: ascii100L + cjk12,
        normalizedBox: CGRect(x: 0.0, y: 0.5, width: 0.5, height: 0.04),
        x: 0, y: 200, w: 942, h: 16, confidence: 0.9,
        words: [OcrWordBox(text: ascii100L + cjk12, x: 0, w: 942)]
    )
    let mixWeightR = OcrCandidateLine(
        text: cjk12 + ascii100R,
        normalizedBox: CGRect(x: 0.4, y: 0.5, width: 0.5, height: 0.04),
        x: 750, y: 200, w: 942, h: 16, confidence: 0.9,
        words: [OcrWordBox(text: cjk12 + ascii100R, x: 750, w: 942)]
    )
    let mixWeightMerged = stitchHorizontalPair(mixWeightL, mixWeightR, fullWidth: 1800, fullHeight: 400, allowGeometricFallback: true)
    check(mixWeightMerged?.text == ascii100L + cjk12 + ascii100R,
          "[R3-P2-4] 中英混排 12 汉字精确重合不得因未加权被策略 2 误拒丢字，实际 \(String(describing: mixWeightMerged?.text.count))")

    // [R3-P3-3] 补充乱码与合法词边界：4 组 Stage 1 图表伪字及带点乱码拦截，连字符标识符与 Bilibili 重复词保留
    for extraJunk in ["dolaoaohoh.", "lahanoollhh", "dabohohnhohholhı", "badodolhalohnh", "allahbbhbb.lhlbh"] {
        check(isLikelyGibberishRescue(extraJunk), "[R3-P3-3] 柱状图乱码必须被拒绝：\(extraJunk)")
    }
    for extraExtreme in ["dolaoaohoh.", "lahanoollhh", "dabohohnhohholhı", "badodolhalohnh"] {
        check(isExtremeBarChartGibberish(extraExtreme), "[R2-P1-2] 极端柱状图乱码高置信仍须拦截：\(extraExtreme)")
    }
    for extraValid in ["load-all-audio", "Bilibili Bilibili", "bilibili.com", "Hallelujah", "Ballladung", "Alındı, halloldu"] {
        check(!isLikelyGibberishRescue(extraValid) && !isExtremeBarChartGibberish(extraValid),
              "[R3-P3-3] 合法词/标识符/品牌不得误判为乱码：\(extraValid)")
    }

    // [R2-P2-5] batchUncoveredClusters：30 条宽（2400px）窄（600px）左对齐交替行应合并为 <=10 批，不触及 24 片截断
    let alternatingClusters = (0..<30).map { i in PixelRect(x: 80, y: 60 + i * 48, w: i % 2 == 0 ? 2400 : 600, h: 16) }
    let altBatched = batchUncoveredClusters(alternatingClusters, maxGapY: 64, maxBatchH: 180)
    check(altBatched.count <= 10 && altBatched.last!.bottom >= alternatingClusters.last!.bottom,
          "[R2-P2-5] 30 条宽窄交替行应左对齐合批不丢尾部，实际 count=\(altBatched.count)")

    // [R2-P1-1] materializeCaptureCrop 与 materializeCrop 紧致步长守卫：非紧致 cropping 视图必须重拷为紧致缓冲
    if let bigSpace = CGColorSpace(name: CGColorSpace.sRGB),
       let bigCtx = CGContext(data: nil, width: 2560, height: 1440, bitsPerComponent: 8, bytesPerRow: 2560 * 4, space: bigSpace, bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue),
       let bigCG = bigCtx.makeImage() {
        let subRect = CGRect(x: 1783, y: 885, width: 777, height: 555)
        if let rawCropped = bigCG.cropping(to: subRect) {
            check(!cgIsTightlyPacked(rawCropped), "[R2-P1-1] raw cropping 视图应识别为非紧致步长")
            let mat = materializeCrop(rawCropped, rect: PixelRect(x: 0, y: 0, w: rawCropped.width, h: rawCropped.height), scale: 1, hasTransparency: false)
            check(mat != nil && cgIsTightlyPacked(mat!), "[R2-P1-1] materializeCrop 对非紧致全图必须拷贝为紧致步长")
        }
        // [R2-P3-2] 5 列带竖框线的方形表格卡片（6 条竖分隔线 = 12 次跳变）必须识别出行谷，不被当配图过滤
        var fiveColTable: [(PixelRect, (Int, Int, Int))] = []
        for vx in [40, 120, 200, 280, 360, 440] {
            fiveColTable.append((PixelRect(x: vx, y: 40, w: 1, h: 280), (60, 60, 60)))
        }
        for rowIdx in 0..<14 {
            let py = 50 + rowIdx * 20
            for px in stride(from: 50, to: 430, by: 10) {
                fiveColTable.append((PixelRect(x: px, y: py, w: 3, h: 10), (20, 20, 20)))
            }
        }
        if let tableRaster = makeImage(width: 500, height: 360, bg: (255, 255, 255), rects: fiveColTable) {
            let tValleys = horizontalTextValleys(tableRaster, in: PixelRect(x: 40, y: 40, w: 401, h: 280))
            check(tValleys.count >= 5, "[R2-P3-2] 5 列带竖框线方形表格应检出多道行谷，实际 \(tValleys.count)")
        }

        // [R2-P2-1] 大于 4MP（>400 万像素）透明检测路径必须区分全不透明 RGBA 与真透明 RGBA
        if let s6k = CGColorSpace(name: CGColorSpace.sRGB),
           let opCtx = CGContext(data: nil, width: 2200, height: 2000, bitsPerComponent: 8, bytesPerRow: 2200 * 4, space: s6k, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue),
           let trCtx = CGContext(data: nil, width: 2200, height: 2000, bitsPerComponent: 8, bytesPerRow: 2200 * 4, space: s6k, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue) {
            opCtx.setFillColor(red: 1, green: 1, blue: 1, alpha: 1)
            opCtx.fill(CGRect(x: 0, y: 0, width: 2200, height: 2000))
            trCtx.clear(CGRect(x: 0, y: 0, width: 2200, height: 2000))
            trCtx.setFillColor(red: 0, green: 0, blue: 0, alpha: 1)
            trCtx.fill(CGRect(x: 100, y: 100, width: 200, height: 40))
            if let opCG = opCtx.makeImage(), let trCG = trCtx.makeImage() {
                check(!cgHasTransparentPixels(opCG), "[R2-P2-1] >4MP 全不透明 RGBA 必须返回 false")
                check(cgHasTransparentPixels(trCG), "[R2-P2-1] >4MP 真透明底 RGBA 必须返回 true")
            }
        }

        let capMat = materializeCaptureCrop(bigCG, cropRect: subRect)
        check(capMat != nil && capMat!.width == 777 && capMat!.height == 555 && cgIsTightlyPacked(capMat!),
              "[R2-P1-1] materializeCaptureCrop 必须产出精准尺寸且紧致步长 CGImage")
    }

    // [R2-P1-1 / R2-P1-2] 补齐外部 QC Round 2 检出的 9 条真实高置信文本，全部不得误判为乱码
    for validR2 in [
        "bilibili.com",
        "1111 1111 1111",
        "ID: 1111111111",
        "load_all_data",
        "Hallelujah",
        "Oh, Hallelujah!",
        "Ballladung",
        "Alındı, halloldu",
        "Adalı halı buldu",
    ] {
        check(!isLikelyGibberishRescue(validR2), "[R2-P1-2] 真实文本/域名/编号/标识符/德土语不得误判为乱码：\(validR2)")
    }

    // [R2-P2-4] batchUncoveredClusters：30 条宽松行距单行集群应合批成少量 <=240px 批次，不丢尾部短行
    let looseClusters = (0..<30).map { i in PixelRect(x: 80, y: 60 + i * 50, w: i < 24 ? 900 : 300, h: 16) }
    let batched = batchUncoveredClusters(looseClusters, maxGapY: 64, maxBatchH: 240)
    check(batched.count <= 10 && batched.allSatisfy({ $0.h <= 240 }) && batched.last!.bottom >= looseClusters.last!.bottom,
          "[R2-P2-4] 30 条宽松单行集群应合批覆盖末行且每批 <=240px，实际 count=\(batched.count)")

    // [P1-1 / R2-P1-1] isLikelyGibberishRescue：精准拦截柱状图/波形乱码，绝不误杀常见英文 UI 标题、德语三同字母词、CSS 色值与合法长词
    for junk in [
        "allahbbhbbbohbhbabhohahobabbadbahbbahaabhaahahhbhodhlll",
        "kullullll",
        "allanlll,",
        "allalallll",
        "lulell",
        "doobooooooohold",
        "balaholhoaalohnh",
        "babchohothohhh",
        "blahooooonlol",
        "alahahohoononl",
        "dolohnhohahnh",
        "allahabadhool",
        "dolabdh nahı",
    ] {
        check(isLikelyGibberishRescue(junk), "[P1-1] 柱状图乱码必须被拒绝：\(junk)")
    }
    for valid in [
        "Hello world",
        "Settings",
        "Accessibility",
        "engineering",
        "sleeplessness",
        "documentation",
        "downloadable",
        "Cloud Build",
        "Local Build",
        "Daily Build",
        "Global Build",
        "Upload Audio",
        "Audio Upload",
        "Allow Audio",
        "Audio Cloud",
        "Audio Modal",
        "Build Tool UI",
        "UI Build Log",
        "Load All Audio",
        "Hello Abdullah",
        "Bestellliste",
        "Kontrollliste",
        "Schifffahrt",
        "Die Bestellliste",
        "#ffffff",
        "#dddddd",
        "assassinations",
        "defenselessness",
        "https://www.example.com/status",
        "Chapter VIII",
        "截屏翻译设置",
        "assess",
        "1",
        "42",
        "$9",
        "8%",
    ] {
        check(!isLikelyGibberishRescue(valid), "[R2-P1-1] 合法文本/标题/德语/色值/数字不得误判为乱码：\(valid)")
    }

    // [P1-4] chooseRecognitionChoice：两遍均为空或碰巧返回相同英文行时 pickedChinese 必须为 false
    let emptyChoice = chooseRecognitionChoice(chineseFirst: noLines, englishFirst: noLines, line: { $0 })
    check(emptyChoice != nil && !emptyChoice!.pickedChinese, "[P1-4] 两遍均为空时 pickedChinese 应为 false")
    let sameEnChoice = chooseRecognitionChoice(chineseFirst: oneLine, englishFirst: oneLine, line: { $0 })
    check(sameEnChoice != nil && !sameEnChoice!.pickedChinese, "[P1-4] 两遍返回相同英文行时 pickedChinese 应为 false")
    let realZhChoice = chooseRecognitionChoice(chineseFirst: [pass("新建任务", row)], englishFirst: [pass("X#51", row)], line: { $0 })
    check(realZhChoice != nil && realZhChoice!.pickedChinese, "[P1-4] 命中真中文时 pickedChinese 应为 true")

    // findUncoveredTextClusters：识别未覆盖的高密度笔画行，跳过已覆盖行、1px 细分隔线、孤立小方块与大型方形高纹理配图
    var strokeRects: [(PixelRect, (Int, Int, Int))] = [
        // 1px 横分隔线（不是文字）
        (PixelRect(x: 20, y: 30, w: 360, h: 1), (40, 40, 40)),
        // 孤立 18×18 小方块图标（宽 < 28，不是文字）
        (PixelRect(x: 20, y: 60, w: 18, h: 18), (40, 40, 40)),
    ]
    // 已覆盖行（y=100..116，x=40..300）
    for x in stride(from: 40, to: 280, by: 6) {
        strokeRects.append((PixelRect(x: x, y: 100, w: 2, h: 14), (20, 20, 20)))
    }
    // 未覆盖的漏检行（y=180..194，x=40..300）
    for x in stride(from: 40, to: 280, by: 6) {
        strokeRects.append((PixelRect(x: x, y: 180, w: 2, h: 14), (20, 20, 20)))
    }
    // [P2-1] 模拟大型高纹理方形配图（260×260），不得挤掉正文行
    for py in stride(from: 240, to: 500, by: 8) {
        for px in stride(from: 40, to: 300, by: 6) {
            strokeRects.append((PixelRect(x: px, y: py, w: 2, h: 6), (35, 35, 35)))
        }
    }
    if let uncRaster = makeImage(width: 420, height: 540, bg: (255, 255, 255), rects: strokeRects) {
        let clusters = findUncoveredTextClusters(uncRaster, covered: [PixelRect(x: 38, y: 98, w: 250, h: 18)])
        check(clusters.count == 1 && clusters[0].y >= 175 && clusters[0].y <= 185 && clusters[0].w >= 200,
              "findUncoveredTextClusters：应只命中 y≈180 的未覆盖文字行并排除大型方形配图，实际 \(clusters)")
    } else {
        check(false, "无法构造 findUncoveredTextClusters 自检图")
    }

    // [P1-3] 16 行紧排 265×256 方形多行正文段落必须靠水平行谷识别为文字并拆成 <=240px 子条，绝不当配图丢弃
    var denseParaRects: [(PixelRect, (Int, Int, Int))] = []
    for rowIdx in 0..<16 {
        let py = 60 + rowIdx * 16
        for px in stride(from: 40, to: 300, by: 6) {
            denseParaRects.append((PixelRect(x: px, y: py, w: 2, h: 10), (20, 20, 20)))
        }
    }
    if let denseRaster = makeImage(width: 400, height: 400, bg: (255, 255, 255), rects: denseParaRects) {
        let denseClusters = findUncoveredTextClusters(denseRaster, covered: [])
        check(!denseClusters.isEmpty && denseClusters[0].h >= 240,
              "[P1-3] 16 行密集 265×256 方形正文段落不得被方形配图过滤器误删，实际 \(denseClusters)")
        if let first = denseClusters.first {
            let slices = buildRescueSlices(denseRaster, cluster: first, maxSliceH: 240)
            check(slices.count >= 2 && slices.allSatisfy({ $0.h <= 240 }),
                  "[P1-3] 密集段落应沿水平行谷拆成 <=240px 子条，实际 \(slices)")
        }
    }

    // [P2-3] 上半屏 600 个单行噪点不得耗尽 512 集群上限，下半屏正文仍须命中
    var speckRects: [(PixelRect, (Int, Int, Int))] = []
    for row in 0..<25 {
        let py = 10 + row * 22
        for col in 0..<25 {
            let px = 10 + col * 64
            for dx in stride(from: 0, to: 28, by: 3) {
                speckRects.append((PixelRect(x: px + dx, y: py, w: 1, h: 1), (20, 20, 20)))
            }
        }
    }
    for x in stride(from: 60, to: 520, by: 6) {
        speckRects.append((PixelRect(x: x, y: 660, w: 2, h: 14), (20, 20, 20)))
    }
    if let speckRaster = makeImage(width: 1700, height: 740, bg: (255, 255, 255), rects: speckRects) {
        let foundAfterSpecks = findUncoveredTextClusters(speckRaster, covered: [])
        check(foundAfterSpecks.contains(where: { $0.y >= 650 && $0.y <= 670 && $0.w >= 400 }),
              "[P2-3] 上半屏 625 个单行碎点不得挤占 512 上限导致下半屏正文失明，实际 \(foundAfterSpecks)")
    }

    // [P2-5] 透明 PNG：Raster 与 upscaleCGImage 统一铺中性灰底，黑字与白字均保持高对比
    if let spaceAlpha = CGColorSpace(name: CGColorSpace.sRGB),
       let ctxAlpha = CGContext(
           data: nil, width: 60, height: 20, bitsPerComponent: 8, bytesPerRow: 0, space: spaceAlpha,
           bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue
       ) {
        ctxAlpha.clear(CGRect(x: 0, y: 0, width: 60, height: 20))
        ctxAlpha.setFillColor(red: 0, green: 0, blue: 0, alpha: 1)
        ctxAlpha.fill(CGRect(x: 5, y: 4, width: 10, height: 12))
        ctxAlpha.setFillColor(red: 1, green: 1, blue: 1, alpha: 1)
        ctxAlpha.fill(CGRect(x: 40, y: 4, width: 10, height: 12))
        if let alphaCG = ctxAlpha.makeImage(),
           let rAlpha = Raster(cgImage: alphaCG),
           let upAlpha = upscaleCGImage(alphaCG, scale: 2),
           let rUpAlpha = Raster(cgImage: upAlpha) {
            let bg1 = rAlpha.rgb(25, 10)
            let blk1 = rAlpha.rgb(10, 10)
            let wht1 = rAlpha.rgb(45, 10)
            let bg2 = rUpAlpha.rgb(50, 20)
            let blk2 = rUpAlpha.rgb(20, 20)
            let wht2 = rUpAlpha.rgb(90, 20)
            check(colorDistance(bg1, blk1) > 250 && colorDistance(bg1, wht1) > 250
                  && colorDistance(bg2, blk2) > 250 && colorDistance(bg2, wht2) > 250,
                  "[P2-5] 透明 PNG 在 Raster 与 upscaleCGImage 下黑/白字均须高对比，rAlpha=(\(bg1),\(blk1),\(wht1)) rUp=(\(bg2),\(blk2),\(wht2))")
        } else {
            check(false, "[P2-5] 无法构造透明 PNG 自检图")
        }
    }

    // materializeCrop：校验顶左裁剪坐标映射精确（含右底角 x>0, bottom==H，防 CGImage.cropping 末行步长越界 SIGBUS）
    if let spaceCrop = CGColorSpace(name: CGColorSpace.sRGB),
       let ctxCrop = CGContext(
           data: nil, width: 100, height: 80, bitsPerComponent: 8, bytesPerRow: 0, space: spaceCrop,
           bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue
       ) {
        ctxCrop.setFillColor(red: 1, green: 1, blue: 1, alpha: 1)
        ctxCrop.fill(CGRect(x: 0, y: 0, width: 100, height: 80))
        // 在顶左 (60, 50) 处画 20×20 纯红块（左下坐标 y = 80 - 70 = 10）
        ctxCrop.setFillColor(red: 0.9, green: 0.1, blue: 0.1, alpha: 1)
        ctxCrop.fill(CGRect(x: 60, y: 10, width: 20, height: 20))
        if let src = ctxCrop.makeImage(),
           let sub = materializeCrop(src, rect: PixelRect(x: 50, y: 40, w: 50, h: 40), scale: 1),
           let rSub = Raster(cgImage: sub) {
            let hit = rSub.rgb(15, 15)    // 对应原图顶左 (65, 55) → 应为红色
            let miss = rSub.rgb(5, 5)     // 对应原图顶左 (55, 45) → 应为白色
            check(sub.width == 50 && sub.height == 40 && hit.0 > 200 && hit.1 < 50 && miss.0 > 240 && miss.1 > 240,
                  "materializeCrop：右底角裁剪坐标映射精确，hit=\(hit) miss=\(miss)")
        } else {
            check(false, "materializeCrop 自检失败")
        }
    }

    // [R2-P1-4] 6K Pro Display XDR (6016×3384) 全不透明 RGBA 图：cgHasTransparentPixels 返回 false，materializeCrop 零拷贝直返不报 nil
    if let space6k = CGColorSpace(name: CGColorSpace.sRGB),
       let ctx6k = CGContext(
           data: nil, width: 6016, height: 3384, bitsPerComponent: 8, bytesPerRow: 0, space: space6k,
           bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue
       ) {
        ctx6k.setFillColor(red: 1, green: 1, blue: 1, alpha: 1)
        ctx6k.fill(CGRect(x: 0, y: 0, width: 6016, height: 3384))
        if let cg6k = ctx6k.makeImage() {
            let full6k = PixelRect(x: 0, y: 0, w: 6016, h: 3384)
            let sub6k = PixelRect(x: 0, y: 100, w: 6016, h: 3184)
            check(!cgHasTransparentPixels(cg6k), "[R2-P1-4] 全不透明 RGBA 6K 截图不得判为有透明像素")
            check(materializeCrop(cg6k, rect: full6k, scale: 1) != nil, "[R2-P1-4] 6K 整图 materializeCrop 不得返回 nil")
            check(materializeCrop(cg6k, rect: sub6k, scale: 1) != nil, "[R2-P1-4] 6K 裁上下边距 materializeCrop 不得受 6000 限幅失败")
            check(materializeCrop(cg6k, rect: PixelRect(x: 0, y: 100, w: 3500, h: 120), scale: 2) != nil, "[R2-P1-4] 2× 超 6000 时应安全退回 1× 而非返回 nil")
        }
    }

    // upscaleCGImage：2× 放大尺寸精确且像素保真
    if let spaceUp = CGColorSpace(name: CGColorSpace.sRGB),
       let ctxUp = CGContext(
           data: nil, width: 20, height: 10, bitsPerComponent: 8, bytesPerRow: 0, space: spaceUp,
           bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue
       ) {
        ctxUp.setFillColor(red: 0.2, green: 0.4, blue: 0.8, alpha: 1)
        ctxUp.fill(CGRect(x: 0, y: 0, width: 20, height: 10))
        if let src = ctxUp.makeImage(), let up = upscaleCGImage(src, scale: 2), let rUp = Raster(cgImage: up) {
            let (ur, ug, ub) = rUp.rgb(20, 10)
            check(up.width == 40 && up.height == 20 && ub > 180 && ur < 80 && ug > 70,
                  "upscaleCGImage：2× 放大应为 40×20 且保真，实际 \(up.width)x\(up.height) rgb=(\(ur),\(ug),\(ub))")
        } else {
            check(false, "upscaleCGImage 自检失败")
        }
    }

    // [R3] 独立复核边界自检：聊天拉长/笑声词放行、极端柱图子集对称、水平瓦片 35px 短尾拼合、可疑窄高框判据与防叠框协调、宽表纵抖动水平合批、高置信结构化金额判据、4K/细长图局部透明条检测
    for chatValid in ["Hahahahaha", "Wooooooo", "Hullabaloo", "Nooooooo", "Sooooooo", "Hallelujah", "bilibili.com", "Hiiiiiii", "Ohhhhhhh", "Ahhhhhhh", "Shhhhhhh", "MMMDIIII", "MDCCCLXXXIIII", "DDDDLLLL"] {
        check(!isLikelyGibberishRescue(chatValid), "[R3] 真实词/聊天表达/罗马数字不得误杀(低置信)：\(chatValid)")
        check(!isExtremeBarChartGibberish(chatValid), "[R3] 真实词/聊天表达/罗马数字不得误杀(高置信)：\(chatValid)")
    }
    for extremeJunk in ["dolaoaohoh.", "lahanoollhh", "balaholhoaalohnh", "dabohohnhohholhı", "badodolhalohnh", "kullullll", "koooollll", "doobooooooohold", "allalallll", "hbhbhlhl.co"] {
        check(isLikelyGibberishRescue(extremeJunk), "[R3] 柱状图伪字应拦截(低置信)：\(extremeJunk)")
        check(isExtremeBarChartGibberish(extremeJunk), "[R3] 柱状图伪字应拦截(高置信)：\(extremeJunk)")
    }
    let seamLeft = OcrCandidateLine(text: "Shipping information is available from the service team", normalizedBox: .zero, x: 100, y: 100, w: 680, h: 18, confidence: 1.0, words: [])
    let seamRight = OcrCandidateLine(text: "available from the service team today", normalizedBox: .zero, x: 500, y: 100, w: 315, h: 18, confidence: 1.0, words: [])
    let seamMerged = mergeRegionLines([
        RegionCandidate(line: seamLeft, interiorMargin: 40, isOwner: true),
        RegionCandidate(line: seamRight, interiorMargin: 40, isOwner: true),
    ], fullWidth: 2400, fullHeight: 400, allowGeometricFallback: true)
    check(seamMerged.count == 1 && seamMerged[0].text == "Shipping information is available from the service team today",
          "[R3-P2-1] 水平瓦片 35px 短尾须完整拼合不丢尾词，实际：\(seamMerged.map(\.text))")
    check(isSuspiciousTallColumnBox(OcrCandidateLine(text: "П!!!!!!", normalizedBox: .zero, x: 1760, y: 920, w: 78, h: 290, confidence: 0.3, words: [])),
          "[R3] 低置信列误识 П!!!!!! 应判可疑窄高框")
    check(isSuspiciousTallColumnBox(OcrCandidateLine(text: ".. ...", normalizedBox: .zero, x: 1752, y: 909, w: 56, h: 346, confidence: 0.5, words: [])),
          "[R3] 纯标点窄高框 .. ... 应判可疑窄高框")
    check(!isSuspiciousTallColumnBox(OcrCandidateLine(text: "中文竖排标题正文", normalizedBox: .zero, x: 100, y: 100, w: 24, h: 240, confidence: 0.5, words: [])),
          "[R3] 真实中文竖排正文不得误判为可疑窄高框")
    check(!isSuspiciousTallColumnBox(OcrCandidateLine(text: "Revenue", normalizedBox: .zero, x: 20, y: 100, w: 20, h: 140, confidence: 0.85, words: [])),
          "[R3] 高置信旋转轴标题不得误判为可疑窄高框")
    // [P2-7] 可疑窄高框重识出同位置竖框时绝不叠出双框
    let lowVertOld = OcrCandidateLine(text: "Quarterly Revenue", normalizedBox: .zero, x: 40, y: 200, w: 48, h: 200, confidence: 0.3, words: [])
    let lowVertDup = OcrCandidateLine(text: "Quarterly Revenue", normalizedBox: .zero, x: 40, y: 200, w: 48, h: 200, confidence: 0.3, words: [])
    let recSame = reconcileSuspiciousTallBoxes(chosen: [lowVertOld], rescued: [lowVertDup])
    check(recSame.chosen.count + recSame.keptRescued.count == 1,
          "[P2-7] 同置信重叠竖框不得双框叠加，实际：\(recSame.chosen.count)+\(recSame.keptRescued.count)")
    let highVertNew = OcrCandidateLine(text: "Quarterly Revenue", normalizedBox: .zero, x: 40, y: 200, w: 48, h: 200, confidence: 0.85, words: [])
    let recUpgrade = reconcileSuspiciousTallBoxes(chosen: [lowVertOld], rescued: [highVertNew])
    check(recUpgrade.chosen.isEmpty && recUpgrade.keptRescued.count == 1 && recUpgrade.keptRescued[0].confidence == 0.85,
          "[P2-7] 高置信新框应干净替换低置信旧框不叠框")
    // [P2-8] 宽表同行各列 1-2px 纵坐标抖动须合并为同一水平带
    let jitterCols = [
        PixelRect(x: 100, y: 100, w: 60, h: 16),
        PixelRect(x: 200, y: 101, w: 60, h: 16),
        PixelRect(x: 300, y: 102, w: 60, h: 16),
        PixelRect(x: 400, y: 100, w: 60, h: 16),
        PixelRect(x: 500, y: 101, w: 60, h: 16),
    ]
    let mergedBands = mergeHorizontalBandClusters(jitterCols)
    check(mergedBands.count == 1 && mergedBands[0].x == 100 && mergedBands[0].right == 560,
          "[P2-8] 1-2px 纵抖动同行 5 列须合为 1 条水平带，实际：\(mergedBands)")
    check(isStrongNumericRescue(OcrCandidateLine(text: "218.24", normalizedBox: .zero, x: 0, y: 0, w: 40, h: 12, confidence: 1.0, words: [])),
          "[R3] 高置信金额 218.24 应允许救回")
    check(isStrongNumericRescue(OcrCandidateLine(text: "$19.99", normalizedBox: .zero, x: 0, y: 0, w: 40, h: 12, confidence: 0.9, words: [])),
          "[R3] 高置信货币 $19.99 应允许救回")
    check(isStrongNumericRescue(OcrCandidateLine(text: "42%", normalizedBox: .zero, x: 0, y: 0, w: 30, h: 12, confidence: 0.9, words: [])),
          "[R3] 高置信百分比 42% 应允许救回")
    check(isStrongNumericRescue(OcrCandidateLine(text: "(42%)", normalizedBox: .zero, x: 0, y: 0, w: 36, h: 12, confidence: 0.9, words: [])),
          "[R3] 高置信括号百分比 (42%) 应允许救回")
    check(isStrongNumericRescue(OcrCandidateLine(text: "(12.5%)", normalizedBox: .zero, x: 0, y: 0, w: 46, h: 12, confidence: 0.9, words: [])),
          "[R3] 高置信括号小数百分比 (12.5%) 应允许救回")
    check(isStrongNumericRescue(OcrCandidateLine(text: "($19)", normalizedBox: .zero, x: 0, y: 0, w: 36, h: 12, confidence: 0.9, words: [])),
          "[R3] 高置信括号负数金额 ($19) 应允许救回")
    check(!isStrongNumericRescue(OcrCandidateLine(text: "40", normalizedBox: .zero, x: 0, y: 0, w: 20, h: 12, confidence: 1.0, words: [])),
          "[R3] 2 位纯整数图表刻度 40 不应走金额救回")
    check(!isStrongNumericRescue(OcrCandidateLine(text: "218.24", normalizedBox: .zero, x: 0, y: 0, w: 40, h: 12, confidence: 0.3, words: [])),
          "[R3] 低置信 0.3 数字不应走金额救回")
    for junkNum in ["..12", "12.", "///12///", "(((($1))))", "A1", "I0", "l1", "O2", "1g", "2m", "1q", "A$1", "12$34", "--12.50", "+-12.50", "++12.50", "--1234", "+-12%", "-$+12", "-$-12", "$125.13%", "₺249.85%", "€12.5%"] {
        check(!isStrongNumericRescue(OcrCandidateLine(text: junkNum, normalizedBox: .zero, x: 0, y: 0, w: 40, h: 12, confidence: 1.0, words: [])),
              "[P3-2 / R4 / R5] 杂点标点数字串、单字母图表噪点或币号+百分号冲突不得走金额救回：\(junkNum)")
    }
    for validNum in ["A$125.13", "C$138.20", "R$ 125.13", "(A$125.13)", "125.13 ₽", "125.13g", "250 g", "12.5k", "37.5°C", "125.13元", "1980円", "2026-11-28", "$-12.50", "-$12.50", "≥169.38%", "≤125.13%", "−161.35%", "±197.57%"] {
        check(isStrongNumericRescue(OcrCandidateLine(text: validNum, normalizedBox: .zero, x: 0, y: 0, w: 50, h: 12, confidence: 0.9, words: [])),
              "[R4-P2] 高置信单字母币种/量纲/多币种结构化数值应允许救回：\(validNum)")
    }
    for tallHalluc in ["MIlI", "ПІШЕ", "ПИЛИНІ", "ШИННІ"] {
        check(isSuspiciousTallColumnBox(OcrCandidateLine(text: tallHalluc, normalizedBox: .zero, x: 1970, y: 1071, w: 78, h: 150, confidence: 0.5, words: [])),
              "[R4-P1-1] 低置信竖条表格幻觉窄高框须识别为可疑：\(tallHalluc)")
    }
    for validAxis in ["Min", "Max", "Sum", "USD", "Line", "Limit", "Minimum", "Million", "Тонн", "ТОНН", "Линия", "ЛИНИЯ", "ЛІНІЯ", "サイズ", "합계"] {
        check(!isSuspiciousTallColumnBox(OcrCandidateLine(text: validAxis, normalizedBox: .zero, x: 100, y: 300, w: 30, h: 120, confidence: 0.5, words: [])),
              "[R4-P2-10] 合法旋转轴标签不得被误判为可疑窄高框：\(validAxis)")
    }
    // [R4-P1-7] reconcileSuspiciousTallBoxes 对宽图微字框的局部碎片、紧邻行擦边、低置信噪点不得误删合法阶段一行，完整替换与截断展开须放行
    if let spaceMicro = CGColorSpace(name: CGColorSpace.sRGB),
       let ctxMicro = CGContext(
           data: nil, width: 240, height: 80, bitsPerComponent: 8, bytesPerRow: 0, space: spaceMicro,
           bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue
       ) {
        ctxMicro.setFillColor(red: 1, green: 1, blue: 1, alpha: 1)
        ctxMicro.fill(CGRect(x: 0, y: 0, width: 240, height: 80))
        ctxMicro.setFillColor(red: 0, green: 0, blue: 0, alpha: 1)
        // 在 top-down y=20..29 绘制 10px 高双竖笔模拟微字笔画（CGContext 原点在左下 -> 80 - 30 = 50）
        for x in stride(from: 24, to: 136, by: 6) {
            ctxMicro.fill(CGRect(x: x, y: 50, width: 2, height: 10))
        }
        if let cgMicro = ctxMicro.makeImage(),
           let microRaster = Raster(cgImage: cgMicro, hasTransparency: false) {
            let origLine = OcrCandidateLine(text: "Total: $12,450", normalizedBox: .zero, x: 20, y: 18, w: 120, h: 14, confidence: 0.9, words: [])
            check(isUnderResolvedWideMicroBox(origLine, in: microRaster, maxRegionCropW: 3840),
                  "[R4-P1-7] 10px 笔画 120px 宽微字框在 4K 下应判待复核")
            // 1) 局部碎片（仅盖住右半 `$12,450`，覆盖 < 70%）不得删掉原整行，且碎片本身丢弃不叠框
            let frag = OcrCandidateLine(text: "$12,450", normalizedBox: .zero, x: 90, y: 18, w: 50, h: 14, confidence: 0.95, words: [])
            let rFrag = reconcileSuspiciousTallBoxes(chosen: [origLine], rescued: [frag], raster: microRaster, maxRegionCropW: 3840)
            check(rFrag.chosen.count == 1 && rFrag.chosen[0].text == "Total: $12,450" && rFrag.keptRescued.isEmpty,
                  "[R4-P1-7] 局部碎片不得删掉原整行或叠框")
            // 2) 紧邻行纵擦边 3px（vOv < 0.45 * 14）不得删掉原行，且紧邻行完整保留
            let adjRow = OcrCandidateLine(text: "Next Row: $9,100", normalizedBox: .zero, x: 20, y: 29, w: 120, h: 14, confidence: 0.95, words: [])
            let rAdj = reconcileSuspiciousTallBoxes(chosen: [origLine], rescued: [adjRow], raster: microRaster, maxRegionCropW: 3840)
            check(rAdj.chosen.count == 1 && rAdj.keptRescued.count == 1,
                  "[R4-P1-7] 紧邻行 3px 擦边必须两行都保留")
            // 3) 低置信 0.3 噪点不得替换高置信原行
            let lowNoise = OcrCandidateLine(text: "T0tal $12,450", normalizedBox: .zero, x: 20, y: 18, w: 120, h: 14, confidence: 0.3, words: [])
            let rNoise = reconcileSuspiciousTallBoxes(chosen: [origLine], rescued: [lowNoise], raster: microRaster, maxRegionCropW: 3840)
            check(rNoise.chosen.count == 1 && rNoise.keptRescued.isEmpty,
                  "[R4-P1-7] 低置信 0.3 噪点不得替换原行")
            // 4) 完整高置信新框（覆盖 >= 70%）应干净替换原微字框
            let cleanFull = OcrCandidateLine(text: "Total: $12,450", normalizedBox: .zero, x: 19, y: 18, w: 122, h: 14, confidence: 0.98, words: [])
            let rFull = reconcileSuspiciousTallBoxes(chosen: [origLine], rescued: [cleanFull], raster: microRaster, maxRegionCropW: 3840)
            check(rFull.chosen.isEmpty && rFull.keptRescued.count == 1 && rFull.keptRescued[0].confidence == 0.98,
                  "[R4-P1-7] 完整高置信新框应干净替换原微字框")
            // 5) 截断短词被更长高置信整词展开（如 `dres` -> `Purple dress`）应替换
            let truncLine = OcrCandidateLine(text: "dres", normalizedBox: .zero, x: 60, y: 18, w: 32, h: 14, confidence: 0.5, words: [])
            let expanded = OcrCandidateLine(text: "Purple dress", normalizedBox: .zero, x: 30, y: 18, w: 72, h: 14, confidence: 0.95, words: [])
            let rExp = reconcileSuspiciousTallBoxes(chosen: [truncLine], rescued: [expanded], raster: microRaster, maxRegionCropW: 3840)
            check(rExp.chosen.isEmpty && rExp.keptRescued.count == 1 && rExp.keptRescued[0].text == "Purple dress",
                  "[R4-P1-7] 截断词被高置信整词展开时应替换旧截断框")
            // 6) [R5-P1-1 / R5-P2-1 / R5-P2-2] 2560px/3840px 宽下的 10px 笔画框允许 2× 复核，同时语义守卫绝不让阶段二把已读对（含 conf=0.5 档）的比较符/正负号/币值改坏
            check(isUnderResolvedWideMicroBox(origLine, in: microRaster, maxRegionCropW: 2560),
                  "[R5-P2-1] 2560px QHD 宽下 10px 微字框仍应允许阶段二 2× 复核修复损坏格")
            let geOld = OcrCandidateLine(text: "≥169.38%", normalizedBox: .zero, x: 20, y: 18, w: 70, h: 16, confidence: 0.5, words: [])
            let geBad = OcrCandidateLine(text: "2169.38%", normalizedBox: .zero, x: 21, y: 18, w: 67, h: 18, confidence: 1.0, words: [])
            let rGe = reconcileSuspiciousTallBoxes(chosen: [geOld], rescued: [geBad], raster: microRaster, maxRegionCropW: 3840)
            check(rGe.chosen.count == 1 && rGe.chosen[0].text == "≥169.38%" && rGe.keptRescued.isEmpty,
                  "[R5-P1-1 / R5-P2-2] 阶段二不得把 conf=0.5 的 ≥169.38% 改坏为 2169.38%")
            let geDropPct = OcrCandidateLine(text: "≥169.38", normalizedBox: .zero, x: 21, y: 18, w: 67, h: 18, confidence: 1.0, words: [])
            let rGeDropPct = reconcileSuspiciousTallBoxes(chosen: [geOld], rescued: [geDropPct], raster: microRaster, maxRegionCropW: 3840)
            check(rGeDropPct.chosen.count == 1 && rGeDropPct.chosen[0].text == "≥169.38%" && rGeDropPct.keptRescued.isEmpty,
                  "[R5-P2-2] 阶段二不得把 ≥169.38% 丢掉百分号改为 ≥169.38")
            let geDropDot = OcrCandidateLine(text: "≥169 38%", normalizedBox: .zero, x: 21, y: 18, w: 67, h: 18, confidence: 1.0, words: [])
            let rGeDropDot = reconcileSuspiciousTallBoxes(chosen: [geOld], rescued: [geDropDot], raster: microRaster, maxRegionCropW: 3840)
            check(rGeDropDot.chosen.count == 1 && rGeDropDot.chosen[0].text == "≥169.38%" && rGeDropDot.keptRescued.isEmpty,
                  "[R5-P2-2] 阶段二不得把 ≥169.38% 丢掉小数点改为 ≥169 38%")
            let smallPctOld = OcrCandidateLine(text: "+5%", normalizedBox: .zero, x: 20, y: 18, w: 40, h: 16, confidence: 0.5, words: [])
            let smallPctBad = OcrCandidateLine(text: "5%", normalizedBox: .zero, x: 20, y: 18, w: 40, h: 16, confidence: 1.0, words: [])
            check(shouldPreserveMicroStage1(old: smallPctOld, over: [smallPctBad]),
                  "[R5-P2-2] 单位数字比较/正负百分比（+5%）也受守卫保护")
            let leOld = OcrCandidateLine(text: "≤125.13%", normalizedBox: .zero, x: 20, y: 18, w: 70, h: 16, confidence: 1.0, words: [])
            let leBad = OcrCandidateLine(text: "$125.13%", normalizedBox: .zero, x: 21, y: 18, w: 67, h: 18, confidence: 1.0, words: [])
            let rLe = reconcileSuspiciousTallBoxes(chosen: [leOld], rescued: [leBad], raster: microRaster, maxRegionCropW: 3840)
            check(rLe.chosen.count == 1 && rLe.chosen[0].text == "≤125.13%" && rLe.keptRescued.isEmpty,
                  "[R5-P1-1] 阶段二不得把 ≤125.13% 改坏为 $125.13%")
            let plusOld = OcrCandidateLine(text: "+249.85%", normalizedBox: .zero, x: 20, y: 18, w: 70, h: 16, confidence: 1.0, words: [])
            let plusBad = OcrCandidateLine(text: "₺249.85%", normalizedBox: .zero, x: 21, y: 18, w: 67, h: 18, confidence: 1.0, words: [])
            let rPlus = reconcileSuspiciousTallBoxes(chosen: [plusOld], rescued: [plusBad], raster: microRaster, maxRegionCropW: 3840)
            check(rPlus.chosen.count == 1 && rPlus.chosen[0].text == "+249.85%" && rPlus.keptRescued.isEmpty,
                  "[R5-P1-1] 阶段二不得把 +249.85% 改坏为 ₺249.85%")
            let audOld = OcrCandidateLine(text: "A$125.13", normalizedBox: .zero, x: 20, y: 18, w: 70, h: 16, confidence: 0.5, words: [])
            let audDropPrefix = OcrCandidateLine(text: "$125.13", normalizedBox: .zero, x: 21, y: 18, w: 67, h: 18, confidence: 1.0, words: [])
            let audTrunc = OcrCandidateLine(text: "A$125.1", normalizedBox: .zero, x: 21, y: 18, w: 67, h: 18, confidence: 1.0, words: [])
            check(shouldPreserveMicroStage1(old: audOld, over: [audDropPrefix]),
                  "[R5-P2-2] 阶段二不得把 A$125.13 丢掉前缀 A 改为 $125.13")
            check(shouldPreserveMicroStage1(old: audOld, over: [audTrunc]),
                  "[R5-P2-2] 阶段二不得把 A$125.13 截断为 A$125.1")
            check(!shouldPreserveMicroStage1(old: audDropPrefix, over: [audOld]),
                  "[R5-R2-P2-2] 阶段二从裸 $125.13 补回前缀 A$125.13 应允许替换")
            check(isWellFormedCurrencyNumeric("¥1,234") && isWellFormedCurrencyNumeric("125.13 ₽") && isWellFormedCurrencyNumeric("($125.13)"),
                  "[R5-P2-2] 零小数/后缀币种/括号负数应识别为结构完整币值")
            check(isStrongNumericRescue(OcrCandidateLine(text: "$−12.50", normalizedBox: .zero, x: 0, y: 0, w: 50, h: 14, confidence: 0.9, words: []))
                  && isStrongNumericRescue(OcrCandidateLine(text: ">=169.38%", normalizedBox: .zero, x: 0, y: 0, w: 60, h: 14, confidence: 0.9, words: [])),
                  "[R5-P3-2] 支持 $−12.50（U+2212）与双字符 ASCII 比较符 >=169.38%")
            let brokenOld = OcrCandidateLine(text: "$164.34%", normalizedBox: .zero, x: 20, y: 18, w: 70, h: 16, confidence: 1.0, words: [])
            let fixedNew = OcrCandidateLine(text: "≤164.34%", normalizedBox: .zero, x: 21, y: 18, w: 67, h: 18, confidence: 1.0, words: [])
            let rFix = reconcileSuspiciousTallBoxes(chosen: [brokenOld], rescued: [fixedNew], raster: microRaster, maxRegionCropW: 3840)
            check(rFix.chosen.isEmpty && rFix.keptRescued.count == 1 && rFix.keptRescued[0].text == "≤164.34%",
                  "[R5-P1-1] 阶段一冲突框 $164.34% 被阶段二干净修复为 ≤164.34% 时应正常替换")
            // 7) [R5-P1-2 / R5-P2-3 / R5-R2-P3-1] parseAmbiguousDollarCell 对 `A5156.31` 仅提取尾部数字 `15631`，匹配 `A$156.31` 并拒绝幻觉 `A$5156.31` 及丢负号
            let prefs: Set<String> = ["A", "HK"]
            let p5 = parseAmbiguousDollarCell("A5156.31", confirmedPrefixes: prefs)
            check(p5?.prefix == "A" && p5?.tailDigits == "15631" && p5?.hasMinus == false,
                  "[R5-P1-2] A5156.31 的尾部数字应为 15631（不含误读位 5）")
            check(matchesRecoveredCurrencyCandidate("A$156.31", wantPrefix: "A", origTailDigits: "15631")
                  && !matchesRecoveredCurrencyCandidate("A$5156.31", wantPrefix: "A", origTailDigits: "15631"),
                  "[R5-P1-2] 复读候选 A$156.31 应通过且幻觉 A$5156.31 应被拒")
            let pHk = parseAmbiguousDollarCell("-HKS1,234.56", confirmedPrefixes: prefs)
            check(pHk?.prefix == "HK" && pHk?.tailDigits == "123456" && pHk?.hasMinus == true
                  && matchesRecoveredCurrencyCandidate("-HK$1,234.56", wantPrefix: "HK", origTailDigits: "123456", origHasMinus: true)
                  && !matchesRecoveredCurrencyCandidate("HK$1,234.56", wantPrefix: "HK", origTailDigits: "123456", origHasMinus: true),
                  "[R5-P2-3 / R5-R2-P3-1] 应支持两位字母前缀与千分位复读并保持负号形态一致")
            // 8) [R6-P1-1] 复合价格+折扣单元格（`$12.13 -10%` / `$12.13-10%` / `$12.13 - 10%` / `A$84.57 -50%`）不应触发币号+百分号冲突且必须通过 isStrongNumericRescue；
            //    同时单值冲突（`$164.34%` / `₺249.85%` / `$-12.50%`）与并排纯整数刻度（`20 40` / `0 50 100`）继续严格拦截
            for okCompound in [
                "$12.13 -10%", "$12.13-10%", "$12.13 - 10%", "$12.13 (-10%)", "$12.13 / -10%",
                "A$84.57 -50%", "€45.00 +15%", "12.13 € -10%", "125.13 ₽ -20%", "12.13 € (-10%)",
                "125.13 € / -10%", "12.13€-10%",
            ] {
                check(!hasCurrencyPercentConflict(okCompound),
                      "[R6-P1-1] 复合价格+折扣 \(okCompound) 不应误判为单值币号+百分号冲突")
                check(isStrongNumericRescue(OcrCandidateLine(text: okCompound, normalizedBox: .zero, x: 0, y: 0, w: 80, h: 14, confidence: 0.9, words: [])),
                      "[R6-P1-1] 复合价格+折扣 \(okCompound) 必须通过阶段二数值救回")
            }
            for badConflict in ["$164.34%", "₺249.85%", "$ 164.34 %", "$-12.50%", "$ - 12.50%", "- $ 12.50%", "A$125.13%"] {
                check(hasCurrencyPercentConflict(badConflict),
                      "[R6-P1-1] 单值冲突 \(badConflict) 必须继续判定为冲突")
                check(!isStrongNumericRescue(OcrCandidateLine(text: badConflict, normalizedBox: .zero, x: 0, y: 0, w: 80, h: 14, confidence: 0.9, words: [])),
                      "[R6-P1-1] 单值冲突 \(badConflict) 必须继续被阶段二数值救回拦截")
            }
            for badTicks in ["20 40", "0 50 100", "10 - 20", "1 -2"] {
                check(!isStrongNumericRescue(OcrCandidateLine(text: badTicks, normalizedBox: .zero, x: 0, y: 0, w: 60, h: 14, confidence: 0.9, words: [])),
                      "[R6-P1-1] 图表纯整数刻度并排 \(badTicks) 不得通过复合数值救回")
            }
            let compOld = OcrCandidateLine(text: "$12.13 -10%", normalizedBox: .zero, x: 20, y: 18, w: 85, h: 16, confidence: 0.9, words: [])
            let compTrunc = OcrCandidateLine(text: "$12.13", normalizedBox: .zero, x: 20, y: 18, w: 50, h: 16, confidence: 1.0, words: [])
            check(shouldPreserveMicroStage1(old: compOld, over: [compTrunc]),
                  "[R6-P1-1] 阶段二不得把完整复合单元格 $12.13 -10% 截断为单值 $12.13")
            let compAudOld = OcrCandidateLine(text: "A$84.57 -50%", normalizedBox: .zero, x: 20, y: 18, w: 95, h: 16, confidence: 0.9, words: [])
            let compAudDropPrefix = OcrCandidateLine(text: "$84.57 -50%", normalizedBox: .zero, x: 20, y: 18, w: 85, h: 16, confidence: 1.0, words: [])
            let compAudTruncDec = OcrCandidateLine(text: "A$84.5 -50%", normalizedBox: .zero, x: 20, y: 18, w: 88, h: 16, confidence: 1.0, words: [])
            let compUsdOld = OcrCandidateLine(text: "$84.57 -50%", normalizedBox: .zero, x: 20, y: 18, w: 85, h: 16, confidence: 0.9, words: [])
            check(shouldPreserveMicroStage1(old: compAudOld, over: [compAudDropPrefix])
                  && shouldPreserveMicroStage1(old: compAudOld, over: [compAudTruncDec])
                  && !shouldPreserveMicroStage1(old: compUsdOld, over: [compAudOld]),
                  "[R6-P2-3] 复合币值须防止丢币种前缀或小数位截断，同时允许裸 $ 向左补全为 A$")
            // 9) [R7-P1-1 / QC] 欧陆/国际千位空格分组金额（含紧连折扣）必须通过强数值救回与阶段一保护，
            //    同时继续严拦纯整数/零起步图表刻度（`20 40` / `0 50 100` / `0 100%` / `0 500 g` / `0 200 €` / `100 200` / `200 400 600`）、畸形多小数点与破损空格数字
            for okGrouped in [
                "1 245,13 €", "1\u{00A0}245,13 €", "1\u{202F}245,13 €", "1 245 678,90 €",
                "1 245 €", "$1 245.13", "A$1 245.13", "1 245,13", "1 245.13", "1 245 g",
                "1 245,13 € -10%", "$1 245.13 -10%", "1 245,13€ -15%",
                "$1 245.13-10%", "1 245,13€-10%", "1 245,13€(-10%)",
            ] {
                check(!hasCurrencyPercentConflict(okGrouped),
                      "[R7-P1-1] 千位空格金额 \(okGrouped) 不应触发币号百分号冲突")
                check(isStrongNumericRescue(OcrCandidateLine(text: okGrouped, normalizedBox: .zero, x: 0, y: 0, w: 90, h: 14, confidence: 0.9, words: [])),
                      "[R7-P1-1] 千位空格金额 \(okGrouped) 必须通过阶段二强数值救回")
            }
            for badGrouped in [
                "20 40", "0 50 100", "0 100%", "0 500 g", "0 200 €", "0 500.0",
                "100 200", "200 400 600", "10 - 20", "12 34 €", "C$268 90", "12.13 30.24 €",
            ] {
                check(!isStrongNumericRescue(OcrCandidateLine(text: badGrouped, normalizedBox: .zero, x: 0, y: 0, w: 90, h: 14, confidence: 0.9, words: [])),
                      "[R7-P1-1] 图表刻度或破损空格数字 \(badGrouped) 必须继续被拒绝")
            }
            check(!isWellFormedCurrencyNumeric("$1,234.56.78"),
                  "[R7-P3-2] 畸形多小数点加逗号串 $1,234.56.78 必须被拒绝")
            let eurOld = OcrCandidateLine(text: "1 245,13 €", normalizedBox: .zero, x: 20, y: 18, w: 72, h: 16, confidence: 0.9, words: [])
            let eurDropSym = OcrCandidateLine(text: "1 245,13", normalizedBox: .zero, x: 20, y: 18, w: 62, h: 16, confidence: 1.0, words: [])
            let eurTrunc = OcrCandidateLine(text: "1 245,1 €", normalizedBox: .zero, x: 20, y: 18, w: 68, h: 16, confidence: 1.0, words: [])
            let eurDropComma = OcrCandidateLine(text: "124513 €", normalizedBox: .zero, x: 20, y: 18, w: 68, h: 16, confidence: 1.0, words: [])
            check(shouldPreserveMicroStage1(old: eurOld, over: [eurDropSym])
                  && shouldPreserveMicroStage1(old: eurOld, over: [eurTrunc])
                  && shouldPreserveMicroStage1(old: eurOld, over: [eurDropComma]),
                  "[R7-P1-1 / P3-2] 阶段二不得把阶段一完整千位空格欧元金额 1 245,13 € 退化为丢币号、截断小数或丢欧陆逗号小数")
        }
    }
    // 10) [QC-P1-1] 像素级验证整数百分比 `±5%` 误读 `15%` 须修正为 `±5%`（绝不可误改为 `±15%`）、吞 `±` 的 `50%` 恢复为 `±50%`，且双数字粘连宽块绝不误删首位 `1`
    if let spacePM = CGColorSpace(name: CGColorSpace.sRGB),
       let ctxPM = CGContext(
           data: nil, width: 140, height: 40, bitsPerComponent: 8, bytesPerRow: 0, space: spacePM,
           bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue
       ) {
        func drawPMCell(_ drawBody: (CGContext) -> Void) -> Raster? {
            ctxPM.setFillColor(red: 1, green: 1, blue: 1, alpha: 1)
            ctxPM.fill(CGRect(x: 0, y: 0, width: 140, height: 40))
            ctxPM.setFillColor(red: 0, green: 0, blue: 0, alpha: 1)
            // 在 top-down y=10..19（CG y=20..29）绘制标准 7×10 像素 `±`（含 1px 隔离行）
            // top stem: top-down y=10..11 (CG y=28..29), x=15
            ctxPM.fill(CGRect(x: 15, y: 28, width: 1, height: 2))
            // crossbar: top-down y=12..13 (CG y=26..27), x=12..18 (w=7)
            ctxPM.fill(CGRect(x: 12, y: 26, width: 7, height: 2))
            // lower stem: top-down y=14..15 (CG y=24..25), x=15
            ctxPM.fill(CGRect(x: 15, y: 24, width: 1, height: 2))
            // gap: top-down y=16..17 (CG y=22..23)
            // bottom bar: top-down y=18..19 (CG y=20..21), x=12..18 (w=7)
            ctxPM.fill(CGRect(x: 12, y: 20, width: 7, height: 2))
            drawBody(ctxPM)
            guard let cg = ctxPM.makeImage() else { return nil }
            return Raster(cgImage: cg, hasTransparency: false)
        }
        // a) 原图 `±5%`（`±` + 1 位数字 `'5'` + `'%'`）：Vision 误读成 `"15%"` -> 必须修成 `"±5%"` 而非 `"±15%"`
        if let r5 = drawPMCell({ c in
            c.fill(CGRect(x: 22, y: 20, width: 6, height: 10)) // '5'
            c.fill(CGRect(x: 31, y: 20, width: 8, height: 10)) // '%'
        }) {
            let line = OcrCandidateLine(text: "15%", normalizedBox: .zero, x: 10, y: 8, w: 34, h: 14, confidence: 0.9, words: [])
            let fixed = fixMisreadPlusMinusLeadingGlyph(chosen: [line], raster: r5)
            check(fixed.count == 1 && fixed[0].text == "±5%",
                  "[QC-P1-1] ±5% 误读为 15% 必须修成 ±5% 而非 ±15%，实得 \(fixed.first?.text ?? "nil")")
        }
        // b) 原图 `±50%`（`±` + 2 位数字 `'5'` `'0'` + `'%'`）：Vision 吞 `±` 读成 `"50%"` -> 必须恢复 `"±50%"`
        if let r50 = drawPMCell({ c in
            c.fill(CGRect(x: 22, y: 20, width: 6, height: 10)) // '5'
            c.fill(CGRect(x: 30, y: 20, width: 6, height: 10)) // '0'
            c.fill(CGRect(x: 39, y: 20, width: 8, height: 10)) // '%'
        }) {
            let line = OcrCandidateLine(text: "50%", normalizedBox: .zero, x: 10, y: 8, w: 42, h: 14, confidence: 0.9, words: [])
            let fixed = fixMisreadPlusMinusLeadingGlyph(chosen: [line], raster: r50)
            check(fixed.count == 1 && fixed[0].text == "±50%",
                  "[QC-P1-1] ±50% 吞掉 ± 读成 50% 必须恢复为 ±50%，实得 \(fixed.first?.text ?? "nil")")
        }
        // c) 原图 `±12.5%` 发生 `'1'` 与 `'2'` 粘连成一个宽 14px 块，Vision 吞 `±` 读成 `"12.5%"` -> 严禁误删 `'1'` 变成 `"±2.5%"`
        if let rFused = drawPMCell({ c in
            c.fill(CGRect(x: 22, y: 20, width: 14, height: 10)) // fused "12" (w=14 > 10*1.15)
            c.fill(CGRect(x: 38, y: 20, width: 2, height: 2))   // '.'
            c.fill(CGRect(x: 42, y: 20, width: 6, height: 10))  // '5'
            c.fill(CGRect(x: 50, y: 20, width: 8, height: 10))  // '%'
        }) {
            let line = OcrCandidateLine(text: "12.5%", normalizedBox: .zero, x: 10, y: 8, w: 52, h: 14, confidence: 0.9, words: [])
            let fixed = fixMisreadPlusMinusLeadingGlyph(chosen: [line], raster: rFused)
            check(fixed.count == 1 && fixed[0].text != "±2.5%",
                  "[QC-P1-1] 双数字粘连 12.5% 绝不可误删首位 1 变成 ±2.5%，实得 \(fixed.first?.text ?? "nil")")
        }
        // d) 原图 `±11%`（两枚窄 `'1'` + 完整连通 `'%'`），Vision 吞 `±` 读成 `"11%"` -> 必须恢复 `"±11%"`，绝不可误吞第二个 `'1'` 改坏成 `"±1%"`
        if let r11 = drawPMCell({ c in
            c.fill(CGRect(x: 22, y: 20, width: 2, height: 10)) // first '1'
            c.fill(CGRect(x: 27, y: 20, width: 2, height: 10)) // second '1'
            c.fill(CGRect(x: 30, y: 20, width: 8, height: 10)) // complete '%'
        }) {
            let line = OcrCandidateLine(text: "11%", normalizedBox: .zero, x: 10, y: 8, w: 32, h: 14, confidence: 0.9, words: [])
            let fixed = fixMisreadPlusMinusLeadingGlyph(chosen: [line], raster: r11)
            check(fixed.count == 1 && fixed[0].text == "±11%",
                  "[R2-P1-1] ±11%（连通 %）吞 ± 读成 11% 必须恢复为 ±11% 而非 ±1%，实得 \(fixed.first?.text ?? "nil")")
        }
        // e) 原图 `±11%`（两枚窄 `'1'` + 三片拆开 `'%'`），Vision 吞 `±` 读成 `"11%"` -> 必须恢复 `"±11%"`
        if let r11Split = drawPMCell({ c in
            c.fill(CGRect(x: 22, y: 20, width: 2, height: 10)) // first '1'
            c.fill(CGRect(x: 27, y: 20, width: 2, height: 10)) // second '1'
            c.fill(CGRect(x: 30, y: 26, width: 2, height: 4))  // '%' top-left ring
            c.fill(CGRect(x: 33, y: 20, width: 2, height: 10)) // '%' diagonal slash
            c.fill(CGRect(x: 36, y: 20, width: 2, height: 4))  // '%' bottom-right ring
        }) {
            let line = OcrCandidateLine(text: "11%", normalizedBox: .zero, x: 10, y: 8, w: 32, h: 14, confidence: 0.9, words: [])
            let fixed = fixMisreadPlusMinusLeadingGlyph(chosen: [line], raster: r11Split)
            check(fixed.count == 1 && fixed[0].text == "±11%",
                  "[R2-P1-1] ±11%（拆片 %）吞 ± 读成 11% 必须恢复为 ±11% 而非 ±1%，实得 \(fixed.first?.text ?? "nil")")
        }
        // f) 原图 `±21%`（`'2'` + 窄 `'1'` + 完整 `'%'`），Vision 吞 `±` 读成 `"21%"` -> 必须恢复 `"±21%"`
        if let r21 = drawPMCell({ c in
            c.fill(CGRect(x: 22, y: 20, width: 5, height: 10)) // '2'
            c.fill(CGRect(x: 28, y: 20, width: 2, height: 10)) // '1'
            c.fill(CGRect(x: 31, y: 20, width: 8, height: 10)) // '%'
        }) {
            let line = OcrCandidateLine(text: "21%", normalizedBox: .zero, x: 10, y: 8, w: 33, h: 14, confidence: 0.9, words: [])
            let fixed = fixMisreadPlusMinusLeadingGlyph(chosen: [line], raster: r21)
            check(fixed.count == 1 && fixed[0].text == "±21%",
                  "[R2-P1-1] ±21% 吞 ± 读成 21% 必须恢复为 ±21%，实得 \(fixed.first?.text ?? "nil")")
        }
        // g) `[R8-P1-2]` 带下划线/超链接的正百分比 `+12.5%`（gap=0px 与 gap=2px）绝不可误改写成 `±12.5%`
        for ulGap in [0, 2] {
            if let sp = CGColorSpace(name: CGColorSpace.sRGB),
               let ctx = CGContext(data: nil, width: 80, height: 40, bitsPerComponent: 8, bytesPerRow: 0, space: sp,
                                   bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue) {
                ctx.setFillColor(red: 1, green: 1, blue: 1, alpha: 1)
                ctx.fill(CGRect(x: 0, y: 0, width: 80, height: 40))
                ctx.setFillColor(red: 0.10, green: 0.34, blue: 0.86, alpha: 1)
                // '+' (x=12..19, y_top=10..17 -> CoreGraphics y=22..30)
                ctx.fill(CGRect(x: 15, y: 22, width: 2, height: 8))
                ctx.fill(CGRect(x: 12, y: 25, width: 8, height: 2))
                // '12.5%' digits (x=22..56, CoreGraphics y=21..31)
                ctx.fill(CGRect(x: 22, y: 21, width: 3, height: 10))
                ctx.fill(CGRect(x: 27, y: 21, width: 6, height: 10))
                ctx.fill(CGRect(x: 35, y: 21, width: 2, height: 2))
                ctx.fill(CGRect(x: 39, y: 21, width: 6, height: 10))
                ctx.fill(CGRect(x: 47, y: 21, width: 8, height: 10))
                // 整行超链接下划线（位于数字底部下方 ulGap px）
                ctx.fill(CGRect(x: 12, y: CGFloat(20 - ulGap), width: 43, height: 1))
                if let cg = ctx.makeImage(), let rUl = Raster(cgImage: cg, hasTransparency: false) {
                    let line = OcrCandidateLine(text: "+12.5%", normalizedBox: .zero, x: 10, y: 8, w: 48, h: Double(15 + ulGap), confidence: 0.95, words: [])
                    let fixed = fixMisreadPlusMinusLeadingGlyph(chosen: [line], raster: rUl)
                    check(fixed.count == 1 && fixed[0].text == "+12.5%",
                          "[R8-P1-2] 带下划线 +12.5% (gap=\(ulGap)px) 绝不可篡改为 ±12.5%，实得 \(fixed.first?.text ?? "nil")")
                }
            }
        }
        // h) `[R8-QC-P1-1]` 无下划线短小数公差 `±2.5` / `±2.2`（小数点 `.` 仅在底行带）绝不可被下划线守卫误拒，同时虚线下划线 `+12.5%` 必须保持 `+12.5%`
        if let r25 = drawPMCell({ c in
            c.fill(CGRect(x: 20, y: 20, width: 7, height: 10)) // '2'
            c.fill(CGRect(x: 28, y: 20, width: 2, height: 2))  // '.' (bottom baseline only)
            c.fill(CGRect(x: 31, y: 20, width: 6, height: 10)) // '5'
        }) {
            let line = OcrCandidateLine(text: "+2.5", normalizedBox: .zero, x: 10, y: 8, w: 30, h: 14, confidence: 0.9, words: [])
            let fixed = fixMisreadPlusMinusLeadingGlyph(chosen: [line], raster: r25)
            check(fixed.count == 1 && fixed[0].text == "±2.5",
                  "[R8-QC-P1-1] 短小数公差 ±2.5 必须恢复为 ±2.5（小数点不可误判为下划线），实得 \(fixed.first?.text ?? "nil")")
        }
        if let r22 = drawPMCell({ c in
            c.fill(CGRect(x: 20, y: 20, width: 7, height: 10)) // '2'
            c.fill(CGRect(x: 27, y: 20, width: 2, height: 2))  // '.' touching '2' on left, 1px blank before second '2'
            c.fill(CGRect(x: 30, y: 20, width: 7, height: 10)) // '2'
        }) {
            let line = OcrCandidateLine(text: "+2.2", normalizedBox: .zero, x: 10, y: 8, w: 30, h: 14, confidence: 0.9, words: [])
            let fixed = fixMisreadPlusMinusLeadingGlyph(chosen: [line], raster: r22)
            check(fixed.count == 1 && fixed[0].text == "±2.2",
                  "[R8-QC-P1-1] 小数点贴左短公差 ±2.2 必须恢复为 ±2.2，实得 \(fixed.first?.text ?? "nil")")
        }
        if let sp = CGColorSpace(name: CGColorSpace.sRGB),
           let ctx = CGContext(data: nil, width: 80, height: 40, bitsPerComponent: 8, bytesPerRow: 0, space: sp,
                               bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue) {
            ctx.setFillColor(red: 1, green: 1, blue: 1, alpha: 1)
            ctx.fill(CGRect(x: 0, y: 0, width: 80, height: 40))
            ctx.setFillColor(red: 0.10, green: 0.34, blue: 0.86, alpha: 1)
            ctx.fill(CGRect(x: 15, y: 22, width: 2, height: 8))
            ctx.fill(CGRect(x: 12, y: 25, width: 8, height: 2))
            ctx.fill(CGRect(x: 22, y: 21, width: 3, height: 10))
            ctx.fill(CGRect(x: 27, y: 21, width: 6, height: 10))
            ctx.fill(CGRect(x: 35, y: 21, width: 2, height: 2))
            ctx.fill(CGRect(x: 39, y: 21, width: 6, height: 10))
            ctx.fill(CGRect(x: 47, y: 21, width: 8, height: 10))
            // 虚线下划线（8px 实段 + 2px 空隙，跨越所有字符间空隙）
            for dx in stride(from: 12, through: 50, by: 10) {
                ctx.fill(CGRect(x: dx, y: 18, width: min(8, 55 - dx), height: 1))
            }
            if let cg = ctx.makeImage(), let rDash = Raster(cgImage: cg, hasTransparency: false) {
                let line = OcrCandidateLine(text: "+12.5%", normalizedBox: .zero, x: 10, y: 8, w: 48, h: 17, confidence: 0.95, words: [])
                let fixed = fixMisreadPlusMinusLeadingGlyph(chosen: [line], raster: rDash)
                check(fixed.count == 1 && fixed[0].text == "+12.5%",
                      "[R8-QC-P1-1] 虚线下划线 +12.5% 绝不可篡改为 ±12.5%，实得 \(fixed.first?.text ?? "nil")")
            }
        }
    }
    if let spaceLocA = CGColorSpace(name: CGColorSpace.sRGB),
       let ctxLocA = CGContext(
           data: nil, width: 3840, height: 2160, bitsPerComponent: 8, bytesPerRow: 0, space: spaceLocA,
           bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue
       ) {
        ctxLocA.setFillColor(red: 1, green: 1, blue: 1, alpha: 1)
        ctxLocA.fill(CGRect(x: 0, y: 0, width: 3840, height: 2160))
        ctxLocA.clear(CGRect(x: 80, y: 2160 - 296, width: 520, height: 26))
        if let cgLocA = ctxLocA.makeImage() {
            check(cgHasTransparentPixels(cgLocA), "[R3] 4K 局部 26px 透明条必须被 cgHasTransparentPixels 检出")
        }
    }
    if let spaceTall = CGColorSpace(name: CGColorSpace.sRGB),
       let ctxTall = CGContext(
           data: nil, width: 400, height: 9000, bitsPerComponent: 8, bytesPerRow: 0, space: spaceTall,
           bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue
       ) {
        ctxTall.setFillColor(red: 1, green: 1, blue: 1, alpha: 1)
        ctxTall.fill(CGRect(x: 0, y: 0, width: 400, height: 9000))
        ctxTall.clear(CGRect(x: 40, y: 4500, width: 200, height: 24))
        if let cgTall = ctxTall.makeImage() {
            check(cgHasTransparentPixels(cgTall), "[P3-3] <=4MP 细长图 (400×9000) 局部 24px 透明条必须被检出")
        }
    }

    let savedPayload = promptKeyResultPayload(action: "save", key: "sk-test-1234")
    check(savedPayload["action"] as? String == "save" && savedPayload["key"] as? String == "sk-test-1234", "promptKeyResultPayload 应保留 action 与 key")
    let cancelPayload = promptKeyResultPayload(action: "cancel", key: nil)
    check(cancelPayload["action"] as? String == "cancel" && cancelPayload["key"] == nil, "promptKeyResultPayload 取消时不应含 key")

    if failures.isEmpty {
        print("selftest ok")
        exit(0)
    }
    for failure in failures { FileHandle.standardError.write("selftest 失败：\(failure)\n".data(using: .utf8)!) }
    exit(1)
}

// MARK: - 坐标换算与冻结屏幕框选

/// 把 AppKit 全局坐标（原点在主屏左下，y 朝上）转成顶左坐标（原点在主屏左上，y 朝下，与 Tauri / CG 一致）。
func cocoaToTopLeftRect(_ cocoaRect: CGRect, primaryHeight: CGFloat) -> CGRect {
    CGRect(
        x: cocoaRect.origin.x,
        y: primaryHeight - (cocoaRect.origin.y + cocoaRect.size.height),
        width: cocoaRect.size.width,
        height: cocoaRect.size.height
    )
}

/// 把 AppKit 全局点坐标（原点在主屏左下，y 朝上）转成顶左全局点坐标（原点在主屏左上，y 朝下）。
func cocoaPointToTopLeft(_ cocoaPoint: CGPoint, primaryHeight: CGFloat) -> CGPoint {
    CGPoint(x: cocoaPoint.x, y: primaryHeight - cocoaPoint.y)
}

/// 桌面候选窗口快照（全局顶左逻辑坐标，按 WindowServer 从前到后的 Z 序排列）。
struct CandidateWindow: Equatable {
    var windowID: UInt32
    var ownerPID: Int32
    var layer: Int
    var alpha: Double
    var bounds: CGRect
}

/// 需要排除的系统桌面/背景/状态栏宿主进程（即便偶发出现 layer == 0 也不作为用户软件窗口预选）。
private let excludedWindowOwnerNames: Set<String> = [
    "Window Server",
    "WindowManager",
    "Dock",
    "Wallpaper",
    "WallpaperAgent",
    "Control Center",
    "SystemUIServer",
    "Notification Center",
]

private func numericCGFloat(_ raw: Any?) -> CGFloat? {
    if let d = raw as? Double, d.isFinite { return CGFloat(d) }
    if let f = raw as? CGFloat, f.isFinite { return f }
    if let i = raw as? Int { return CGFloat(i) }
    if let n = raw as? NSNumber {
        let d = n.doubleValue
        if d.isFinite { return CGFloat(d) }
    }
    return nil
}

/// 从 `CGWindowListCopyWindowInfo` 字典数组筛选出可自动预选的用户软件窗口，保持从前到后的 Z 序。
func parseCandidateWindows(from rawList: [[String: Any]], excludingPIDs: Set<Int32>) -> [CandidateWindow] {
    var out: [CandidateWindow] = []
    out.reserveCapacity(rawList.count)
    for entry in rawList {
        let isOnscreen = (entry[kCGWindowIsOnscreen as String] as? Bool) ?? true
        if !isOnscreen { continue }

        let pid: Int32
        if let p32 = entry[kCGWindowOwnerPID as String] as? Int32 {
            pid = p32
        } else if let pInt = entry[kCGWindowOwnerPID as String] as? Int {
            pid = Int32(pInt)
        } else if let num = entry[kCGWindowOwnerPID as String] as? NSNumber {
            pid = num.int32Value
        } else {
            continue
        }
        if excludingPIDs.contains(pid) { continue }

        if let ownerName = entry[kCGWindowOwnerName as String] as? String,
           excludedWindowOwnerNames.contains(ownerName) {
            continue
        }

        let layer: Int
        if let l = entry[kCGWindowLayer as String] as? Int {
            layer = l
        } else if let num = entry[kCGWindowLayer as String] as? NSNumber {
            layer = num.intValue
        } else {
            continue
        }
        // 仅保留正常软件窗口（layer=0）与软件内悬浮工具面板/模态框（0..<20），
        // 严格过滤桌面/小组件（<0）、Dock 全屏容器（20）、系统菜单栏（24）、状态栏（25）及输入法浮层
        guard layer >= 0 && layer < 20 else { continue }

        let alpha = Double(numericCGFloat(entry[kCGWindowAlpha as String]) ?? 1.0)
        guard alpha > 0.01 else { continue }

        guard let boundsDict = entry[kCGWindowBounds as String] as? [String: Any] else { continue }
        let rect: CGRect
        if let cgRect = CGRect(dictionaryRepresentation: boundsDict as CFDictionary) {
            rect = cgRect
        } else if let x = numericCGFloat(boundsDict["X"]),
                  let y = numericCGFloat(boundsDict["Y"]),
                  let w = numericCGFloat(boundsDict["Width"]),
                  let h = numericCGFloat(boundsDict["Height"]) {
            rect = CGRect(x: x, y: y, width: w, height: h)
        } else {
            continue
        }
        guard rect.width.isFinite, rect.height.isFinite, rect.width >= 24, rect.height >= 24 else {
            continue
        }

        let winID: UInt32
        if let u = entry[kCGWindowNumber as String] as? UInt32 {
            winID = u
        } else if let i = entry[kCGWindowNumber as String] as? Int, i >= 0 {
            winID = UInt32(i)
        } else if let num = entry[kCGWindowNumber as String] as? NSNumber {
            winID = num.uint32Value
        } else {
            winID = 0
        }

        out.append(CandidateWindow(windowID: winID, ownerPID: pid, layer: layer, alpha: alpha, bounds: rect))
    }
    return out
}

func collectOnScreenCandidateWindows(excludingPIDs: Set<Int32>) -> [CandidateWindow] {
    let raw = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? []
    return parseCandidateWindows(from: raw, excludingPIDs: excludingPIDs)
}

func screenContainsGlobalPoint(_ screenTopLeft: CGRect, _ point: CGPoint, strict: Bool) -> Bool {
    guard screenTopLeft.width > 0, screenTopLeft.height > 0 else { return false }
    if strict {
        return screenTopLeft.contains(point)
    }
    return point.x >= screenTopLeft.minX && point.x <= screenTopLeft.maxX
        && point.y >= screenTopLeft.minY && point.y <= screenTopLeft.maxY
}

/// 在指定显示器 `screenTopLeft` 上查找光标 `globalPoint` 正下方的最上层候选窗口，返回该显示器局部顶左矩形。
func pickHoveredWindowRect(
    globalPoint: CGPoint,
    candidates: [CandidateWindow],
    screenTopLeft: CGRect
) -> CGRect? {
    guard screenContainsGlobalPoint(screenTopLeft, globalPoint, strict: false) else { return nil }
    let probe = CGPoint(
        x: min(max(globalPoint.x, screenTopLeft.minX), max(screenTopLeft.minX, screenTopLeft.maxX - 0.01)),
        y: min(max(globalPoint.y, screenTopLeft.minY), max(screenTopLeft.minY, screenTopLeft.maxY - 0.01))
    )
    guard let hit = candidates.first(where: { $0.bounds.contains(probe) }) else {
        return nil
    }
    let clipped = hit.bounds.intersection(screenTopLeft)
    guard !clipped.isNull, clipped.width >= 12, clipped.height >= 12 else {
        return nil
    }
    return CGRect(
        x: clipped.minX - screenTopLeft.minX,
        y: clipped.minY - screenTopLeft.minY,
        width: clipped.width,
        height: clipped.height
    )
}

enum PointerReleaseOutcome: Equatable {
    case selectCustom(start: CGPoint, end: CGPoint)
    case selectPreselected(CGRect)
    case stayInSelection
}

let captureDragSlop: CGFloat = 4.0

func hasPointerExceededDragSlop(start: CGPoint, current: CGPoint, slop: CGFloat = captureDragSlop) -> Bool {
    hypot(current.x - start.x, current.y - start.y) >= slop
}

/// 判定鼠标左键松开时应走自由框选、确认预选窗口，还是留在冻屏继续选择。
func resolvePointerRelease(
    start: CGPoint,
    end: CGPoint,
    exceededDragSlop: Bool,
    lockedHoverRect: CGRect?
) -> PointerReleaseOutcome {
    let didDrag = exceededDragSlop || hasPointerExceededDragSlop(start: start, current: end)
    if didDrag {
        return .selectCustom(start: start, end: end)
    }
    if let pre = lockedHoverRect, pre.width >= 12, pre.height >= 12 {
        return .selectPreselected(pre)
    }
    return .stayInSelection
}

struct CaptureSelection: Equatable {
    let x: Double
    let y: Double
    let w: Double
    let h: Double
    let scale: Double
    let bounds: [Double]
    let cropRect: CGRect
}

/// 由局部拖框起终点、当前屏顶左范围、冻结帧物理像素宽高算出精确对齐的裁剪矩形与覆盖层逻辑落点。
func computeSelection(
    start: CGPoint,
    end: CGPoint,
    screenTopLeft: CGRect,
    imageWidth: Int,
    imageHeight: Int,
    minPoints: CGFloat = 12.0
) -> CaptureSelection? {
    guard screenTopLeft.width > 0, screenTopLeft.height > 0, imageWidth > 0, imageHeight > 0 else {
        return nil
    }
    let maxW = screenTopLeft.width
    let maxH = screenTopLeft.height
    let sx = min(max(start.x, 0), maxW)
    let sy = min(max(start.y, 0), maxH)
    let ex = min(max(end.x, 0), maxW)
    let ey = min(max(end.y, 0), maxH)
    let left = min(sx, ex)
    let top = min(sy, ey)
    let width = abs(ex - sx)
    let height = abs(ey - sy)
    guard width >= minPoints, height >= minPoints else { return nil }

    let scaleX = CGFloat(imageWidth) / maxW
    let scaleY = CGFloat(imageHeight) / maxH
    let pxLeft = max(0, min(imageWidth, Int((left * scaleX).rounded(.down))))
    let pxTop = max(0, min(imageHeight, Int((top * scaleY).rounded(.down))))
    let pxRight = max(pxLeft + 1, min(imageWidth, Int(((left + width) * scaleX).rounded(.up))))
    let pxBottom = max(pxTop + 1, min(imageHeight, Int(((top + height) * scaleY).rounded(.up))))
    let cropRect = CGRect(x: pxLeft, y: pxTop, width: pxRight - pxLeft, height: pxBottom - pxTop)

    return CaptureSelection(
        x: Double(screenTopLeft.minX + CGFloat(pxLeft) / scaleX),
        y: Double(screenTopLeft.minY + CGFloat(pxTop) / scaleY),
        w: Double(CGFloat(pxRight - pxLeft) / scaleX),
        h: Double(CGFloat(pxBottom - pxTop) / scaleY),
        scale: Double(scaleX),
        bounds: [Double(screenTopLeft.minX), Double(screenTopLeft.minY), Double(screenTopLeft.maxX), Double(screenTopLeft.maxY)],
        cropRect: cropRect
    )
}

// MARK: - 大图分带切分与漏检补救（避免 Apple Vision 下采样漏掉正文行）

/// 单行里一个词的全图像素框（原点左上）。
struct OcrWordBox: Equatable {
    let text: String
    let x: Double
    let w: Double
}

/// 一条已映射回全图坐标系的 OCR 候选行（既可来自整图，也可来自子区域或补救裁剪）。
struct OcrCandidateLine: Equatable {
    let text: String
    /// 全图归一化坐标（原点左下，[0..1]，供 `pickRecognition` / `hasForeignText` 直接复用）
    let normalizedBox: CGRect
    /// 全图像素坐标（原点左上）
    let x: Double
    let y: Double
    let w: Double
    let h: Double
    let confidence: Float
    let words: [OcrWordBox]
}

/// 一块 OCR 识别区域：`crop` 是送给 Vision 的裁剪框，`owner` 是归属区（无重叠），
/// `cuts*` 标记该边是否切在画面内容内部（用于识别并丢弃被切边截断的残片）。
struct OcrRegionSpec: Equatable {
    let crop: PixelRect
    let owner: PixelRect
    let cutsTop: Bool
    let cutsBottom: Bool
    let cutsLeft: Bool
    let cutsRight: Bool
}

/// 带归属/切边信息的候选行，供跨区域拼接去重排序。
struct RegionCandidate {
    let line: OcrCandidateLine
    let interiorMargin: Double
    let isOwner: Bool
}

/// 超过该阈值（宽 > 1280 或高 > 820）时启动内容感知分带，避免 Vision 内部整图下采样导致清晰正文整行漏检；
/// 1280×820 以内的常规拖框与全部现有夹具走单次整图识别，零额外开销。
let bandedOcrMaxWidth = 1280
let bandedOcrMaxHeight = 820
let bandedOcrOverlapHalf = 64
let bandedOcrMaxRegions = 12

/// 裁掉四周与外缘同色的纯色空白边距（逐像素 step=1 绝不漏掉 1px 细竖笔，遇到内容立即提前返回；保留 `pad` 像素安全留白）。
func trimMargins(_ raster: Raster, in full: PixelRect, pad: Int = 32) -> PixelRect {
    guard full.w > 0, full.h > 0 else { return full }
    let topAnchor = raster.rgb(full.x, full.y)
    let botAnchor = raster.rgb(full.x, full.bottom - 1)

    func rowMatches(_ y: Int, anchor: (Int, Int, Int)) -> Bool {
        for x in full.x..<full.right {
            if colorDistance(raster.rgb(x, y), anchor) > 24 { return false }
        }
        return true
    }

    func colMatches(_ x: Int, anchor: (Int, Int, Int), top: Int, bottom: Int) -> Bool {
        for y in top..<bottom {
            if colorDistance(raster.rgb(x, y), anchor) > 24 { return false }
        }
        return true
    }

    var top = full.y
    while top < full.bottom && rowMatches(top, anchor: topAnchor) { top += 1 }
    if top >= full.bottom { return full }

    var bottom = full.bottom - 1
    while bottom > top && rowMatches(bottom, anchor: botAnchor) { bottom -= 1 }

    // [P3-3] 在已裁完上/下边缘的区间 [top..bottom] 内实际取左右边缘像素作锚色，避免异色纯色顶栏（如深色标题栏+白色正文）
    // 污染左右白边锚色导致左右白边未裁；若锚色不同于已确认的顶/底边距色，须连续 >= 2 列同色才裁，绝不裁掉 1px 贴边细笔
    let leftAnchor = raster.rgb(full.x, top)
    let leftMatchesVert = (top > full.y && colorDistance(leftAnchor, topAnchor) <= 24)
        || (bottom < full.bottom - 1 && colorDistance(leftAnchor, botAnchor) <= 24)
    var left = full.x
    if leftMatchesVert
        || (full.w >= 2
            && colMatches(full.x, anchor: leftAnchor, top: top, bottom: bottom + 1)
            && colMatches(full.x + 1, anchor: leftAnchor, top: top, bottom: bottom + 1)) {
        while left < full.right && colMatches(left, anchor: leftAnchor, top: top, bottom: bottom + 1) { left += 1 }
    }
    if left >= full.right { return full }

    let topRightAnchor = raster.rgb(full.right - 1, full.y)
    let botRightAnchor = raster.rgb(full.right - 1, full.bottom - 1)
    let rightAnchor = raster.rgb(full.right - 1, top)
    let rightMatchesVert = (top > full.y && colorDistance(rightAnchor, topRightAnchor) <= 24)
        || (bottom < full.bottom - 1 && colorDistance(rightAnchor, botRightAnchor) <= 24)
    var right = full.right - 1
    if rightMatchesVert
        || (full.w >= 2
            && colMatches(full.right - 1, anchor: rightAnchor, top: top, bottom: bottom + 1)
            && colMatches(full.right - 2, anchor: rightAnchor, top: top, bottom: bottom + 1)) {
        while right > left && colMatches(right, anchor: rightAnchor, top: top, bottom: bottom + 1) { right -= 1 }
    }

    let x0 = max(full.x, left - pad)
    let y0 = max(full.y, top - pad)
    let x1 = min(full.right, right + 1 + pad)
    let y1 = min(full.bottom, bottom + 1 + pad)
    return PixelRect(x: x0, y: y0, w: max(1, x1 - x0), h: max(1, y1 - y0))
}

/// 纵向分栏切分的水平最大半重叠宽度（双侧最多 96px，且严格夹紧在真实空白栏缝内部，绝不切入邻栏正文）。
let bandedOcrGutterOverlapHalf = 48

/// 一道已验证的纵向空白栏缝 `[start, end)`。
struct VerticalGutter: Equatable {
    let start: Int
    let end: Int
    var mid: Int { (start + end) / 2 }
    var width: Int { end - start }
}

/// 在宽区域（> 1400px）中间 50% 寻找真正空白的纵向栏缝（宽度 >= 24px），绝不拦腰切穿任何正文、1× 细字或粗体实心笔画。
/// 每列先取众数背景色，检查整列相对背景色的偏离（连续偏离 >= 4px 或总偏离 > 1.5% 即非空白，仅放行 1–3px 水平细分隔线）；
/// 同时要求切分后左右两栏均存在真实非背景内容，避免把单栏页右侧大片留白误拆成空栏。
func findVerticalGutter(_ raster: Raster, in rect: PixelRect, minGutterWidth: Int = 24) -> VerticalGutter? {
    guard rect.w > 1400, rect.h >= 40 else { return nil }
    let searchLeft = max(rect.x + 1, rect.x + rect.w / 4)
    let searchRight = min(rect.right - 1, rect.right - rect.w / 4)
    guard searchRight - searchLeft >= minGutterWidth else { return nil }

    let maxTotalDiffRows = max(3, rect.h / 65)  // <= ~1.5%

    func columnBackground(_ x: Int) -> (Int, Int, Int)? {
        let sampleCount = 9
        var samples: [(Int, Int, Int)] = []
        samples.reserveCapacity(sampleCount)
        for i in 0..<sampleCount {
            let sy = rect.y + (rect.h - 1) * i / (sampleCount - 1)
            samples.append(raster.rgb(x, sy))
        }
        // 至少 6/9 个采样点同色才可能是均匀空白列
        for cand in samples {
            var agree = 0
            for other in samples where colorDistance(cand, other) <= 24 { agree += 1 }
            if agree >= 6 { return cand }
        }
        return nil
    }

    func isCleanColumn(_ x: Int) -> Bool {
        guard let colBg = columnBackground(x) else { return false }
        var totalDiff = 0
        var run = 0
        for y in rect.y..<rect.bottom {
            let cur = raster.rgb(x, y)
            let bgDiff = colorDistance(cur, colBg)
            let hDiff = max(
                colorDistance(cur, raster.rgb(x - 1, y)),
                colorDistance(cur, raster.rgb(x + 1, y))
            )
            // 仅对高度 <= 3px 的细横分隔线放行；任何竖向/字形笔画或实心粗块（偏离背景连续 >= 4px 或带横向跳变）直接拒绝
            if bgDiff > 24 || hDiff > 24 {
                totalDiff += 1
                run += 1
                if run >= 4 || totalDiff > maxTotalDiffRows { return false }
            } else {
                run = 0
            }
        }
        return true
    }

    /// 校验区间 [x0, x1) 内确实有非单色背景的横向笔画内容（避免把整片空白边距拆成一栏）。
    func hasVisibleContent(x0: Int, x1: Int) -> Bool {
        guard x1 - x0 >= 32 else { return false }
        let stepY = max(2, rect.h / 120)
        var strokeRows = 0
        var y = rect.y
        while y < rect.bottom {
            var transitions = 0
            var prev = raster.rgb(x0, y)
            var x = x0 + 2
            while x < x1 {
                let cur = raster.rgb(x, y)
                if colorDistance(cur, prev) > 28 {
                    transitions += 1
                    if transitions >= 6 {
                        strokeRows += 1
                        if strokeRows >= 2 { return true }
                        break
                    }
                }
                prev = cur
                x += 2
            }
            y += stepY
        }
        return false
    }

    let center = rect.x + rect.w / 2
    var bestStart = -1
    var bestLen = 0
    var curStart = -1
    var curLen = 0

    func finishRun() {
        guard curLen >= minGutterWidth else { curStart = -1; curLen = 0; return }
        if curLen > bestLen {
            bestLen = curLen
            bestStart = curStart
        } else if curLen == bestLen && bestStart >= 0 {
            let curMid = curStart + curLen / 2
            let bestMid = bestStart + bestLen / 2
            if abs(curMid - center) < abs(bestMid - center) {
                bestStart = curStart
            }
        }
        curStart = -1
        curLen = 0
    }

    for x in searchLeft..<searchRight {
        if isCleanColumn(x) {
            if curStart < 0 { curStart = x }
            curLen += 1
        } else {
            finishRun()
        }
    }
    finishRun()

    guard bestStart >= 0 else { return nil }
    let gutterEnd = bestStart + bestLen
    guard hasVisibleContent(x0: rect.x, x1: bestStart),
          hasVisibleContent(x0: gutterEnd, x1: rect.right) else {
        return nil
    }
    return VerticalGutter(start: bestStart, end: gutterEnd)
}

/// 规划 OCR 阶段一识别区域：
/// - 小图（`<= 1280×820`）单区直出，零额外开销；
/// - 大图先裁纯色边距，再仅沿真实空白栏缝切分（最多 3 栏，且水平重叠严格限制在空白栏缝 `[start, end)` 内，绝不切入邻栏正文）；
/// - 窄/中宽栏（`cw <= 1800`）按健康宽高比重叠横带切分（上限放开到 `bandedOcrMaxRegions = 12`）；
/// - 超宽无纵缝单栏（`cw > 1800`，如 3K/4K/5K 全宽网页与宽矮图）：严禁切成超高宽高比全景横带（会导致 Vision 召回暴跌），
///   阶段一保持整幅（或超高长图按 `aspect <= 2.2` 分段）作为无损基线，偶发漏行或宽矮全漏交由阶段二按行谷/水平分块拼接补救，
///   确保召回率数学上单调不低于旧版整图。
func planOcrRegions(width: Int, height: Int, raster: Raster?) -> [OcrRegionSpec] {
    let full = PixelRect(x: 0, y: 0, w: width, h: height)
    guard width > 0, height > 0 else { return [] }
    if width <= bandedOcrMaxWidth && height <= bandedOcrMaxHeight {
        return [OcrRegionSpec(crop: full, owner: full, cutsTop: false, cutsBottom: false, cutsLeft: false, cutsRight: false)]
    }

    let content = raster.map { trimMargins($0, in: full, pad: 32) } ?? full
    if content.w <= bandedOcrMaxWidth && content.h <= bandedOcrMaxHeight {
        let trimmedArea = Double(content.w) * Double(content.h)
        let fullArea = Double(width) * Double(height)
        if trimmedArea >= fullArea * 0.96 {
            return [OcrRegionSpec(crop: full, owner: full, cutsTop: false, cutsBottom: false, cutsLeft: false, cutsRight: false)]
        }
        return [OcrRegionSpec(crop: content, owner: content, cutsTop: false, cutsBottom: false, cutsLeft: false, cutsRight: false)]
    }

    struct PaneSpec {
        let owner: PixelRect
        let cropX: Int
        let cropRight: Int
        let cutsLeft: Bool
        let cutsRight: Bool
    }

    // [P2-2] 仅沿真实空白栏缝拆分横向多栏（最多 3 栏），水平重叠严格落在 `[gutter.start, gutter.end)` 内，绝不越缝切入邻栏正文
    var panes: [PaneSpec] = [
        PaneSpec(owner: content, cropX: content.x, cropRight: content.right, cutsLeft: false, cutsRight: false)
    ]
    if let raster = raster {
        while panes.count < 3 {
            guard let idx = panes.indices.max(by: { panes[$0].owner.w < panes[$1].owner.w }),
                  panes[idx].owner.w > 1400,
                  let gutter = findVerticalGutter(raster, in: panes[idx].owner) else { break }
            let target = panes[idx]
            let splitX = gutter.mid
            let leftOwner = PixelRect(x: target.owner.x, y: target.owner.y, w: splitX - target.owner.x, h: target.owner.h)
            let rightOwner = PixelRect(x: splitX, y: target.owner.y, w: target.owner.right - splitX, h: target.owner.h)
            guard leftOwner.w >= 120, rightOwner.w >= 120 else { break }
            let overlapHalf = min(bandedOcrGutterOverlapHalf, gutter.width / 2)
            let leftCropRight = min(content.right, min(gutter.end, splitX + overlapHalf))
            let rightCropX = max(content.x, max(gutter.start, splitX - overlapHalf))
            panes.replaceSubrange(idx...idx, with: [
                PaneSpec(owner: leftOwner, cropX: target.cropX, cropRight: leftCropRight, cutsLeft: target.cutsLeft, cutsRight: true),
                PaneSpec(owner: rightOwner, cropX: rightCropX, cropRight: target.cropRight, cutsLeft: true, cutsRight: target.cutsRight),
            ])
        }
    }

    // [P1-2] 放开单栏 5 带硬顶，充分利用 `bandedOcrMaxRegions = 12` 配额
    let maxRowsPerPane = max(1, bandedOcrMaxRegions / max(1, panes.count))
    var regions: [OcrRegionSpec] = []
    for pane in panes {
        let r = pane.owner
        let cx = pane.cropX
        let cw = max(1, pane.cropRight - pane.cropX)
        if cw > 1800 {
            // [P0-1 / R2-P2-5] 超宽单栏严禁切成宽高比 > 2.2 的细长全景带：
            // 仅当 r.h >= minBandH * 2（确保每带高度 >= minBandH + overlap，纵横比严格 <= 2.2）时做健康纵切
            let minBandH = max(1200, (cw * 5) / 11)
            if r.h < minBandH * 2 || maxRowsPerPane == 1 {
                regions.append(OcrRegionSpec(
                    crop: PixelRect(x: cx, y: r.y, w: cw, h: r.h),
                    owner: r,
                    cutsTop: false, cutsBottom: false,
                    cutsLeft: pane.cutsLeft, cutsRight: pane.cutsRight
                ))
                continue
            }
            let rows = min(maxRowsPerPane, max(2, r.h / minBandH))
            for row in 0..<rows {
                let ownTop = r.y + (r.h * row) / rows
                let ownBot = r.y + (r.h * (row + 1)) / rows
                let cropTop = row == 0 ? r.y : max(r.y, ownTop - bandedOcrOverlapHalf)
                let cropBot = row == rows - 1 ? r.bottom : min(r.bottom, ownBot + bandedOcrOverlapHalf)
                let ownerRect = PixelRect(x: r.x, y: ownTop, w: r.w, h: max(1, ownBot - ownTop))
                let cropRect = PixelRect(x: cx, y: cropTop, w: cw, h: max(1, cropBot - cropTop))
                regions.append(OcrRegionSpec(
                    crop: cropRect, owner: ownerRect,
                    cutsTop: row > 0, cutsBottom: row < rows - 1,
                    cutsLeft: pane.cutsLeft, cutsRight: pane.cutsRight
                ))
            }
            continue
        }

        // [R2-P2-5 / R3-P2-3] 中宽栏（1401..1800）同样严格保证每带纵横比 <= 2.2（r.h > (targetH - overlap)*2 时才切 2 带）
        let targetH = cw > 1400 ? max(820, (cw * 5) / 11) : 640
        let minSplitH = cw > 1400 ? max(bandedOcrMaxHeight, (targetH - bandedOcrOverlapHalf) * 2) : bandedOcrMaxHeight
        if r.h <= minSplitH || maxRowsPerPane == 1 {
            regions.append(OcrRegionSpec(
                crop: PixelRect(x: cx, y: r.y, w: cw, h: r.h),
                owner: r,
                cutsTop: false, cutsBottom: false,
                cutsLeft: pane.cutsLeft, cutsRight: pane.cutsRight
            ))
            continue
        }
        let rows = cw > 1400
            ? min(maxRowsPerPane, max(2, r.h / targetH))
            : min(maxRowsPerPane, max(2, Int(ceil(Double(r.h) / Double(targetH)))))
        for row in 0..<rows {
            let ownTop = r.y + (r.h * row) / rows
            let ownBot = r.y + (r.h * (row + 1)) / rows
            let cropTop = row == 0 ? r.y : max(r.y, ownTop - bandedOcrOverlapHalf)
            let cropBot = row == rows - 1 ? r.bottom : min(r.bottom, ownBot + bandedOcrOverlapHalf)
            let ownerRect = PixelRect(x: r.x, y: ownTop, w: r.w, h: max(1, ownBot - ownTop))
            let cropRect = PixelRect(x: cx, y: cropTop, w: cw, h: max(1, cropBot - cropTop))
            regions.append(OcrRegionSpec(
                crop: cropRect, owner: ownerRect,
                cutsTop: row > 0, cutsBottom: row < rows - 1,
                cutsLeft: pane.cutsLeft, cutsRight: pane.cutsRight
            ))
        }
    }
    // [R2-P3-3] 若最终归于单区且 trimMargins 仅裁掉不足 4% 的极窄边，直接保留整图 full 零拷贝直通；
    // 保留对 8%–15% 深色窗框/侧栏的裁边以维持 4K 细小中文的 Vision 分辨率精度
    if regions.count == 1 && regions[0].crop != full {
        let trimmedArea = Double(regions[0].crop.w) * Double(regions[0].crop.h)
        let fullArea = Double(width) * Double(height)
        if trimmedArea >= fullArea * 0.96 {
            return [OcrRegionSpec(crop: full, owner: full, cutsTop: false, cutsBottom: false, cutsLeft: false, cutsRight: false)]
        }
    }
    return regions.isEmpty
        ? [OcrRegionSpec(crop: full, owner: full, cutsTop: false, cutsBottom: false, cutsLeft: false, cutsRight: false)]
        : regions
}

/// 计算一条候选行距离本区域内部切边的最小安全距（外边缘不是切边，返回极大值）。
func regionInteriorMargin(_ line: OcrCandidateLine, in region: OcrRegionSpec) -> Double {
    var margin = Double.greatestFiniteMagnitude
    if region.cutsTop { margin = min(margin, line.y - Double(region.crop.y)) }
    if region.cutsBottom { margin = min(margin, Double(region.crop.bottom) - (line.y + line.h)) }
    if region.cutsLeft { margin = min(margin, line.x - Double(region.crop.x)) }
    if region.cutsRight { margin = min(margin, Double(region.crop.right) - (line.x + line.w)) }
    return margin
}

/// 判断两条候选行是否重叠为同一视觉行（用于跨带去重与补救过滤）。
func linesOverlap(_ a: OcrCandidateLine, _ b: OcrCandidateLine, threshold: Double = 0.45) -> Bool {
    let vOv = min(a.y + a.h, b.y + b.h) - max(a.y, b.y)
    let hOv = min(a.x + a.w, b.x + b.w) - max(a.x, b.x)
    let minH = min(a.h, b.h)
    let minW = min(a.w, b.w)
    guard minH > 0, minW > 0 else { return false }
    return vOv >= threshold * minH && hOv >= threshold * minW
}

/// 严格传递的阅读顺序比较器（上→下，左→右，再按文案）。
func readingOrderBefore(_ a: OcrCandidateLine, _ b: OcrCandidateLine) -> Bool {
    if a.y != b.y { return a.y < b.y }
    if a.x != b.x { return a.x < b.x }
    return a.text < b.text
}

private func normalizeStitchToken(_ s: String) -> String {
    s.lowercased().trimmingCharacters(in: CharacterSet.punctuationCharacters)
}

/// 尝试将同一视觉行上左右交错重叠的两段候选行无重复拼接（服务于 `[P2-4]` 交错拆行去重与超宽图水平分块跨缝拼接）。
/// `allowGeometricFallback == true` 仅用于显式水平重叠分块（280px 重叠区）里 OCR 在接缝处偶发 1 字差异的几何中线兜底。
func stitchHorizontalPair(
    _ left: OcrCandidateLine,
    _ right: OcrCandidateLine,
    fullWidth: Double = 0,
    fullHeight: Double = 0,
    allowGeometricFallback: Bool = false
) -> OcrCandidateLine? {
    let minH = min(left.h, right.h)
    let maxH = max(left.h, right.h)
    guard minH > 0, maxH > 0 else { return nil }
    let vOv = min(left.y + left.h, right.y + right.h) - max(left.y, right.y)
    let leftMidY = left.y + left.h * 0.5
    let rightMidY = right.y + right.h * 0.5
    guard vOv >= 0.55 * minH, abs(leftMidY - rightMidY) <= 0.45 * maxH else { return nil }

    let leftRight = left.x + left.w
    let rightRight = right.x + right.w
    guard left.x < right.x - 4.0, leftRight > right.x, rightRight > leftRight + 10.0 else { return nil }
    let hOv = leftRight - right.x

    func makeMerged(text: String, words: [OcrWordBox]) -> OcrCandidateLine {
        let nx = min(left.x, right.x)
        let ny = min(left.y, right.y)
        let nr = max(leftRight, rightRight)
        let nb = max(left.y + left.h, right.y + right.h)
        let nw = max(1.0, nr - nx)
        let nh = max(1.0, nb - ny)
        let norm: CGRect
        if fullWidth > 0 && fullHeight > 0 {
            norm = CGRect(x: nx / fullWidth, y: 1.0 - (ny + nh) / fullHeight, width: nw / fullWidth, height: nh / fullHeight)
        } else {
            norm = left.normalizedBox.union(right.normalizedBox)
        }
        return OcrCandidateLine(
            text: text,
            normalizedBox: norm,
            x: nx, y: ny, w: nw, h: nh,
            confidence: max(left.confidence, right.confidence),
            words: words
        )
    }

    let seamX = (right.x + leftRight) * 0.5
    func geometricWords() -> [OcrWordBox] {
        if left.words.isEmpty && right.words.isEmpty { return [] }
        let lw = left.words.filter { $0.x + $0.w * 0.5 < seamX }
        var rw = right.words.filter { $0.x + $0.w * 0.5 >= seamX }
        // [R2-P2-4] 清理横跨 seamX 严重重叠的边界词框，杜绝拼接后词框重叠
        if let lastL = lw.last, let firstR = rw.first {
            let boxOv = (lastL.x + lastL.w) - firstR.x
            if boxOv > maxH * 0.8 {
                rw = rw.filter { $0.x >= lastL.x + lastL.w - maxH * 0.5 }
            }
        }
        return lw + rw
    }
    func hasStraddlingWordBoxOverlap() -> Bool {
        let lw = left.words.filter { $0.x + $0.w * 0.5 < seamX }
        let rw = right.words.filter { $0.x + $0.w * 0.5 >= seamX }
        guard let lastL = lw.last, let firstR = rw.first else { return false }
        return ((lastL.x + lastL.w) - firstR.x) > maxH * 0.8
    }

    // 策略 1：空格分词前后缀对齐（英文/拉丁语系，允许跳过接缝边缘最多 1 个可能被腰斩的残词）
    let lToks = left.text.split(whereSeparator: { $0.isWhitespace }).map(String.init)
    let rToks = right.text.split(whereSeparator: { $0.isWhitespace }).map(String.init)
    if lToks.count >= 2 && rToks.count >= 2 {
        var bestMatch: (dropL: Int, dropR: Int, k: Int)?
        let drops: [(Int, Int)] = [(0, 0), (1, 0), (0, 1), (1, 1)]
        for (dl, dr) in drops {
            guard lToks.count > dl && rToks.count > dr else { continue }
            let effL = Array(lToks.dropLast(dl))
            let effR = Array(rToks.dropFirst(dr))
            let maxK = min(effL.count, effR.count)
            for k in stride(from: maxK, through: 1, by: -1) {
                var allMatch = true
                for i in 0..<k {
                    let a = normalizeStitchToken(effL[effL.count - k + i])
                    let b = normalizeStitchToken(effR[i])
                    if a.isEmpty || a != b { allMatch = false; break }
                }
                if !allMatch { continue }
                // [P2-1] 单词重合须经几何位置核验，避免 280px 重叠区两端恰好同为 `the`/`of` 而错拼并复制整段重叠区
                if k == 1 {
                    let single = normalizeStitchToken(effR[0])
                    if left.words.count == lToks.count && right.words.count == rToks.count {
                        let lw = left.words[effL.count - 1]
                        let rw = right.words[dr]
                        let gap = abs((lw.x + lw.w * 0.5) - (rw.x + rw.w * 0.5))
                        if gap > max(lw.w, rw.w) + maxH * 3.0 { continue }
                    } else if single.count < 4 {
                        continue
                    }
                }
                if let prev = bestMatch {
                    if k > prev.k || (k == prev.k && (dl + dr) < (prev.dropL + prev.dropR)) {
                        bestMatch = (dl, dr, k)
                    }
                } else {
                    bestMatch = (dl, dr, k)
                }
                break
            }
        }
        if let m = bestMatch {
            let effL = Array(lToks.dropLast(m.dropL))
            let effR = Array(rToks.dropFirst(m.dropR))
            let tail = effR.dropFirst(m.k)
            let mergedText = (effL + tail).joined(separator: " ")
            let mergedWords: [OcrWordBox]
            if left.words.count == lToks.count && right.words.count == rToks.count {
                let keptL = Array(left.words.prefix(effL.count))
                let keptR = Array(right.words.dropFirst(m.dropR + m.k))
                mergedWords = keptL + keptR
            } else {
                mergedWords = geometricWords()
            }
            return makeMerged(text: mergedText, words: mergedWords)
        }
    }

    // 策略 2：逐字符前后缀对齐（仅用于中文/日文/韩文或无空格长串，绝不绕过策略 1 对英文多词行的几何位置检验）
    let lChars = Array(left.text)
    let rChars = Array(right.text)
    // [R3-P2-4] 按视觉宽度加权（CJK 宽字 2.0、ASCII/窄字 1.0），避免中英混排长行因等宽估算偏差误拒精确长重合或错切重叠区
    func visualPrefix(_ chars: [Character]) -> [Double] {
        var pref = [Double](repeating: 0.0, count: chars.count + 1)
        for i in 0..<chars.count {
            let w: Double = (chars[i].unicodeScalars.first?.value ?? 0) >= 0x2E80 ? 2.0 : 1.0
            pref[i + 1] = pref[i] + w
        }
        return pref
    }
    let lVis = visualPrefix(lChars)
    let rVis = visualPrefix(rChars)
    let lVisTotal = max(1.0, lVis.last ?? 1.0)
    let rVisTotal = max(1.0, rVis.last ?? 1.0)

    let allowCharStitch = lToks.count < 2 || rToks.count < 2 || hasChineseRun(left.text) || hasChineseRun(right.text)
    if allowCharStitch && lChars.count >= 2 && rChars.count >= 2 {
        var bestChar: (dropL: Int, dropR: Int, k: Int)?
        for dl in 0...min(2, lChars.count - 1) {
            for dr in 0...min(2, rChars.count - 1) {
                let effL = Array(lChars.dropLast(dl))
                let effR = Array(rChars.dropFirst(dr))
                let maxK = min(effL.count, effR.count)
                let minK = (dl == 0 && dr == 0 && hOv <= maxH * 2.5) ? 1 : 2
                if maxK < minK { continue }
                for k in stride(from: maxK, through: minK, by: -1) {
                    var ok = true
                    for i in 0..<k {
                        if effL[effL.count - k + i] != effR[i] { ok = false; break }
                    }
                    if !ok { continue }
                    // [R2-P2-4 / R3-P2-4] 按视觉宽度加权估算重合区间中心位置，杜绝相距 200+px 同词错拼，同时保护中英混排精确长重合
                    let lStartIdx = lChars.count - dl - k
                    let lEndIdx = lChars.count - dl
                    let leftCenterX = left.x + left.w * ((lVis[lStartIdx] + lVis[lEndIdx]) * 0.5 / lVisTotal)
                    let rightCenterX = right.x + right.w * ((rVis[dr] + rVis[dr + k]) * 0.5 / rVisTotal)
                    let baseGap = max(maxH * 5.0, min(hOv * 0.45, 160.0))
                    let maxAllowedGap = (dl == 0 && dr == 0 && k >= 6) ? max(baseGap, hOv * 0.8) : baseGap
                    if abs(leftCenterX - rightCenterX) > maxAllowedGap { continue }
                    if let prev = bestChar {
                        if k > prev.k || (k == prev.k && (dl + dr) < (prev.dropL + prev.dropR)) {
                            bestChar = (dl, dr, k)
                        }
                    } else {
                        bestChar = (dl, dr, k)
                    }
                    break
                }
            }
        }
        if let m = bestChar {
            let effL = lChars.dropLast(m.dropL)
            let effR = rChars.dropFirst(m.dropR + m.k)
            let mergedText = String(effL) + String(effR)
            // [P2-1 / R2-P2-4] 无空格中文或存在跨 seamX 重叠词框时重建精准全宽单盒，避免 280px 重叠词框残留
            let nx = min(left.x, right.x)
            let nw = max(1.0, max(leftRight, rightRight) - nx)
            let stitchedWords: [OcrWordBox] = ((left.words.count <= 1 && right.words.count <= 1) || hasStraddlingWordBoxOverlap())
                ? [OcrWordBox(text: mergedText, x: nx, w: nw)]
                : geometricWords()
            return makeMerged(text: mergedText, words: stitchedWords)
        }
    }

    // 策略 3：仅限显式水平重叠分块（allowGeometricFallback == true）且重叠宽 >= 40px 时，按重叠区中线几何拼接
    guard allowGeometricFallback, hOv >= 40.0 else { return nil }
    // [P2-1 / R2-P2-4] 仅对无 CJK 且边界词框未跨 seamX 重叠的多词空格文本走逐词中线切分；
    // 含空格 CJK 或宽跨缝词框直接走下方视觉宽度加权中线切分，绝不重复整段 280px 重叠区
    if left.words.count >= 2 && right.words.count >= 2
        && !hasChineseRun(left.text) && !hasChineseRun(right.text)
        && !hasStraddlingWordBoxOverlap() {
        let mergedWords = geometricWords()
        if !mergedWords.isEmpty {
            let mergedText = mergedWords.map(\.text).joined(separator: " ")
            return makeMerged(text: mergedText, words: mergedWords)
        }
    }
    let lTargetVis = max(0.1, min(0.95, (seamX - left.x) / max(1.0, left.w))) * lVisTotal
    let rTargetVis = max(0.05, min(0.9, (seamX - right.x) / max(1.0, right.w))) * rVisTotal
    var lCut = 1
    while lCut < lChars.count && lVis[lCut] < lTargetVis { lCut += 1 }
    var rCut = 0
    while rCut < rChars.count && rVis[rCut] < rTargetVis { rCut += 1 }
    let mergedText = String(lChars.prefix(lCut)) + String(rChars.dropFirst(rCut))
    guard !mergedText.trimmingCharacters(in: .whitespaces).isEmpty else { return nil }
    let nx = min(left.x, right.x)
    let nw = max(1.0, max(leftRight, rightRight) - nx)
    return makeMerged(text: mergedText, words: [OcrWordBox(text: mergedText, x: nx, w: nw)])
}

/// 对同一视觉行上的交错重叠片段依次做水平拼接，消除跨缝重复与半截断行。
/// 排序严格按 `(x, y, text)` 字典序保证严格弱序（Strict Weak Ordering），左段必先于右段被访问。
func stitchHorizontalLines(
    _ lines: [OcrCandidateLine],
    fullWidth: Double = 0,
    fullHeight: Double = 0,
    allowGeometricFallback: Bool = false
) -> [OcrCandidateLine] {
    guard lines.count >= 2 else { return lines }
    var working = lines.sorted { a, b in
        if a.x != b.x { return a.x < b.x }
        if a.y != b.y { return a.y < b.y }
        return a.text < b.text
    }
    var changed = true
    var guardRounds = 0
    while changed && guardRounds < 8 {
        changed = false
        guardRounds += 1
        var out: [OcrCandidateLine] = []
        var used = [Bool](repeating: false, count: working.count)
        for i in 0..<working.count {
            if used[i] { continue }
            var cur = working[i]
            used[i] = true
            var extended = true
            while extended {
                extended = false
                for j in 0..<working.count where !used[j] {
                    if let stitched = stitchHorizontalPair(
                        cur,
                        working[j],
                        fullWidth: fullWidth,
                        fullHeight: fullHeight,
                        allowGeometricFallback: allowGeometricFallback
                    ) {
                        cur = stitched
                        used[j] = true
                        extended = true
                        changed = true
                    }
                }
            }
            out.append(cur)
        }
        working = out
    }
    working.sort(by: readingOrderBefore)
    return working
}

/// 判断两条同视觉行候选框是否为「互不包含的交错跨缝续段」（一方在左侧伸出 >12px、另一方在右侧伸出 >12px 且中间重叠不超过上限）。
/// `[R2-P1-3 / R3-P2-1]` 纵带合并保持水平重叠比 `<=0.75`（防跨纵带抖动重复行），水平瓦片放宽至 `1.0` 并在拼接后以 `>=0.70` 二次去重兜底。
private func isStaggeredHorizontalOverlap(_ a: OcrCandidateLine, _ b: OcrCandidateLine, maxOverlapRatio: Double = 0.75) -> Bool {
    let minH = min(a.h, b.h)
    let maxH = max(a.h, b.h)
    let minW = min(a.w, b.w)
    guard minH > 0, maxH > 0, minW > 0 else { return false }
    let vOv = min(a.y + a.h, b.y + b.h) - max(a.y, b.y)
    let aMidY = a.y + a.h * 0.5
    let bMidY = b.y + b.h * 0.5
    guard vOv >= 0.55 * minH, abs(aMidY - bMidY) <= 0.45 * maxH else { return false }
    let aRight = a.x + a.w
    let bRight = b.x + b.w
    let hOv = min(aRight, bRight) - max(a.x, b.x)
    guard hOv > 0, hOv / minW <= maxOverlapRatio else { return false }
    return (a.x < b.x - 12.0 && bRight > aRight + 12.0) || (b.x < a.x - 12.0 && aRight > bRight + 12.0)
}

/// 合并多区域识别结果：丢弃被内部切边拦腰截断的残片，优先保留远离切边、达到可靠置信档、跨度完整、精细置信高、归属本区的版本；
/// - `[P2-4]` 若低置信完整长行（`conf >= 0.3`, 远离切边）完全覆盖已保留的高置信短片段（宽 >= 1.4× 且多 >= 3 字符），用完整长行替换短片段；
/// - `[P1-2 / R2-P1-3]` 仅对水平重叠不超过上限的互不包含交错片段保留至 `stitchHorizontalLines`，并在拼接后对未拼合且重叠 `>= 0.70` 的残留对做二次去重兜底。
func mergeRegionLines(
    _ candidates: [RegionCandidate],
    fullWidth: Double = 0,
    fullHeight: Double = 0,
    allowGeometricFallback: Bool = false
) -> [OcrCandidateLine] {
    let filtered = candidates.filter { !($0.interiorMargin < 3.0 && $0.line.h < 80.0) }
    func rankKey(_ item: RegionCandidate) -> (Int, Int, Int, Int, Int, Int) {
        let safe = item.interiorMargin >= 16.0 ? 1 : 0
        let usableConf = item.line.confidence >= 0.3 ? 1 : 0
        let strongConf = item.line.confidence >= 0.5 ? 1 : 0
        let widthBucket = Int((item.line.w / 8.0).rounded())
        let confBucket = Int((item.line.confidence * 20.0).rounded())
        let owner = item.isOwner ? 1 : 0
        return (safe, usableConf, strongConf, widthBucket, confBucket, owner)
    }
    let sorted = filtered.sorted { lhs, rhs in
        let lk = rankKey(lhs)
        let rk = rankKey(rhs)
        if lk != rk { return lk > rk }
        return readingOrderBefore(lhs.line, rhs.line)
    }
    // [R3-P2-1] 水平瓦片模式（allowGeometricFallback == true）允许跨 280px 瓦片缝仅伸出 13..49px 的短尾/短头进入 stitchHorizontalLines 拼合，
    // 未拼合的高重叠残留由下方 >= 0.70 二次去重兜底，纵带模式仍保持 0.75 上限
    let staggerMaxRatio = allowGeometricFallback ? 1.0 : 0.75
    var kept: [OcrCandidateLine] = []
    kept.reserveCapacity(sorted.count)
    for item in sorted {
        let overlapping = kept.indices.filter { idx in
            linesOverlap(kept[idx], item.line, threshold: 0.45)
                && !isStaggeredHorizontalOverlap(kept[idx], item.line, maxOverlapRatio: staggerMaxRatio)
        }
        if overlapping.isEmpty {
            kept.append(item.line)
            continue
        }
        // [P2-4] 保护远离切边、达到可用置信度 (>=0.3) 的完整长行，防止被高置信短片段吞掉
        if item.interiorMargin >= 16.0 && item.line.confidence >= 0.3 && !isAllBoxLike(item.line.text) {
            let dominatesAll = overlapping.allSatisfy { idx in
                let prev = kept[idx]
                let hOv = min(prev.x + prev.w, item.line.x + item.line.w) - max(prev.x, item.line.x)
                return item.line.w >= prev.w * 1.4
                    && item.line.text.count >= prev.text.count + 3
                    && hOv >= prev.w * 0.8
            }
            if dominatesAll {
                for idx in overlapping.reversed() { kept.remove(at: idx) }
                kept.append(item.line)
            }
        }
    }
    let stitched = stitchHorizontalLines(kept, fullWidth: fullWidth, fullHeight: fullHeight, allowGeometricFallback: allowGeometricFallback)
    // [R2-P1-3] 二次去重兜底：未能拼合且重叠 >= 0.70 的残留对（如纵带抖动 + 中段 1 字差异），按强置信/宽度/精细置信择优去重
    guard stitched.count >= 2 else { return stitched }
    let ranked = stitched.sorted { a, b in
        let aKey = (a.confidence >= 0.5 ? 1 : 0, Int((a.w / 8.0).rounded()), Int((a.confidence * 20.0).rounded()), a.text.count)
        let bKey = (b.confidence >= 0.5 ? 1 : 0, Int((b.w / 8.0).rounded()), Int((b.confidence * 20.0).rounded()), b.text.count)
        if aKey != bKey { return aKey > bKey }
        return readingOrderBefore(a, b)
    }
    var finalKept: [OcrCandidateLine] = []
    finalKept.reserveCapacity(ranked.count)
    for line in ranked {
        if finalKept.contains(where: { linesOverlap($0, line, threshold: 0.70) }) { continue }
        finalKept.append(line)
    }
    finalKept.sort(by: readingOrderBefore)
    return finalKept
}

/// 检测矩形内部干净的水平行间空白谷（返回每道谷的中心 y 坐标）。
/// 用于 `[P1-3]` 区分「周期性留白的多行密集正文段落」与「无行间空隙的连续纹理照片/配图」，并供长段落沿行谷安全切分成小字放大子条。
/// `[P3-1]` 按相邻像素局部跳变（`colorDistance(cur, prev) > 26`，最多容忍 6 次即 3 条竖分隔线）判空行，兼容横向渐变底与带竖线表格卡片。
func horizontalTextValleys(_ raster: Raster, in rect: PixelRect) -> [Int] {
    guard rect.w >= 28, rect.h >= 24 else { return [] }
    let x0 = max(0, rect.x)
    let x1 = min(raster.width, rect.right)
    let y0 = max(0, rect.y)
    let y1 = min(raster.height, rect.bottom)
    let rw = x1 - x0
    let rh = y1 - y0
    guard rw >= 28, rh >= 24 else { return [] }

    let maxBlankTransitions = min(14, max(6, rw / 32))
    var isBlank = [Bool](repeating: false, count: rh)
    for dy in 0..<rh {
        let y = y0 + dy
        var trans = 0
        var prev = raster.rgb(x0, y)
        var blank = true
        var x = x0 + 1
        while x < x1 {
            let cur = raster.rgb(x, y)
            if colorDistance(cur, prev) > 26 {
                trans += 1
                if trans > maxBlankTransitions { blank = false; break }
            }
            prev = cur
            x += 1
        }
        isBlank[dy] = blank
    }

    // 提取被 >= 7px 墨迹行隔开的干净空白谷（连续 >= 2 行纯背景，或在较高段落内夹在 >= 7px 正文行之间的 >= 1 行干净空隙）
    var valleys: [Int] = []
    var dy = 0
    // 先跳过顶部连续空行
    while dy < rh && isBlank[dy] { dy += 1 }
    var inkRun = 0
    while dy < rh {
        if !isBlank[dy] {
            inkRun += 1
            dy += 1
            continue
        }
        let vStart = dy
        while dy < rh && isBlank[dy] { dy += 1 }
        let vLen = dy - vStart
        // 尾部纯空白不是行间谷
        guard dy < rh else { break }
        // 向前看下一段墨迹高度，确认是真实正文行而非 6px 网格噪点
        var nextInk = 0
        var peek = dy
        while peek < rh && !isBlank[peek] {
            nextInk += 1
            peek += 1
        }
        let minValleyLen = rh >= 120 ? 1 : 2
        if vLen >= minValleyLen && inkRun >= 7 && nextInk >= 7 {
            valleys.append(y0 + vStart + vLen / 2)
        }
        inkRun = 0
    }
    return valleys
}

/// 阶段二漏检探测：在像素图里扫描未被任何已识别行覆盖的高对比度横向文字笔画集群（如 Vision 偶发漏掉的整行正文）。
/// - `[P3-2]` 笔画跳变阈值 26（兼容暗黑模式低对比灰字）；
/// - `[P2-3]` 离开活跃窗口的无效单行碎点立即丢弃，绝不挤占 512 集群上限；
/// - `[P1-3]` 大型近似方形集群经 `horizontalTextValleys` 检验：有 `>= 2` 道行间空白谷则判定为多行正文保留，无行谷才当配图过滤。
func findUncoveredTextClusters(_ raster: Raster, covered: [PixelRect], maxClusters: Int = 24) -> [PixelRect] {
    let W = raster.width
    let H = raster.height
    guard W >= 200, H >= 120 else { return [] }

    // 预扩展已覆盖框（横向 ±4px、纵向 ±3px）
    let paddedBoxes: [PixelRect] = covered.compactMap { b in
        raster.clip(PixelRect(x: b.x - 4, y: b.y - 3, w: b.w + 8, h: b.h + 6))
    }

    // 桶索引：按 32px 行块索引 covered 框，避免每行遍历全量框
    let bucketShift = 5
    let bucketCount = (H >> bucketShift) + 1
    var buckets = [[PixelRect]](repeating: [], count: bucketCount)
    for box in paddedBoxes {
        let b0 = max(0, box.y >> bucketShift)
        let b1 = min(bucketCount - 1, (box.bottom - 1) >> bucketShift)
        if b0 <= b1 {
            for b in b0...b1 { buckets[b].append(box) }
        }
    }

    struct Cluster {
        var x0: Int
        var y0: Int
        var x1: Int
        var y1: Int
        var rowHits: Int
        var maxSegW: Int
    }

    // [R4-P1-1] 统一逐行扫描（stepY = 1, minHits = 3），彻底消除 >1200px 大图上 11–13px 小字表格因纵向平移 1px 落到偶行而漏检的奇偶行盲区
    let stepY = 1
    let minHits = 3
    let maxTotalClusters = 512
    var active: [Cluster] = []
    var finished: [Cluster] = []
    var rowSpans: [(Int, Int)] = []

    func isRetirableValid(_ c: Cluster) -> Bool {
        let cw = c.x1 - c.x0 + 1
        let ch = c.y1 - c.y0 + 1
        return ch >= 6 && cw >= 28 && c.rowHits >= minHits
    }

    func pushSegment(y: Int, x0: Int, x1: Int) {
        let segW = x1 - x0
        // 找出所有与当前段在水平容差 36px 内相邻的活跃集群并合并（同时把多分支汇合，免除 O(N³) 后处理）
        var hitIndices: [Int] = []
        for i in active.indices {
            if x0 <= active[i].x1 + 36 && x1 >= active[i].x0 - 36 {
                hitIndices.append(i)
            }
        }
        if let first = hitIndices.first {
            active[first].x0 = min(active[first].x0, x0)
            active[first].y0 = min(active[first].y0, y)
            active[first].x1 = max(active[first].x1, x1)
            active[first].y1 = max(active[first].y1, y)
            active[first].rowHits += 1
            active[first].maxSegW = max(active[first].maxSegW, segW)
            if hitIndices.count > 1 {
                for idx in hitIndices.dropFirst().reversed() {
                    let other = active.remove(at: idx)
                    active[first].x0 = min(active[first].x0, other.x0)
                    active[first].y0 = min(active[first].y0, other.y0)
                    active[first].x1 = max(active[first].x1, other.x1)
                    active[first].y1 = max(active[first].y1, other.y1)
                    active[first].rowHits += other.rowHits
                    active[first].maxSegW = max(active[first].maxSegW, other.maxSegW)
                }
            }
        } else if active.count < 256 && finished.count < maxTotalClusters {
            active.append(Cluster(x0: x0, y0: y, x1: x1, y1: y, rowHits: 1, maxSegW: segW))
        }
    }

    var y = 1
    while y < H - 1 {
        // [P2-3] 离开 16px 竖向合并窗口的集群先验效再归档，单行碎点立即丢弃不占 512 上限
        if !active.isEmpty {
            var keptActive: [Cluster] = []
            keptActive.reserveCapacity(active.count)
            for c in active {
                if y - c.y1 > 16 {
                    if isRetirableValid(c) && finished.count < maxTotalClusters {
                        finished.append(c)
                    }
                } else {
                    keptActive.append(c)
                }
            }
            active = keptActive
        }

        rowSpans.removeAll(keepingCapacity: true)
        for box in buckets[y >> bucketShift] where y >= box.y && y < box.bottom {
            rowSpans.append((box.x, box.right))
        }
        if rowSpans.count > 1 {
            rowSpans.sort { $0.0 < $1.0 }
        }
        var mergedCov: [(Int, Int)] = []
        for span in rowSpans {
            if let last = mergedCov.last, span.0 <= last.1 {
                mergedCov[mergedCov.count - 1].1 = max(last.1, span.1)
            } else {
                mergedCov.append(span)
            }
        }

        // [P3-2] 仅在未覆盖 x 区间内扫描横向笔画跳变（diff > 26，覆盖暗黑低对比次级灰字）
        var uncX = 1
        var covIdx = 0
        while uncX < W - 1 {
            var spanEnd = W - 1
            if covIdx < mergedCov.count {
                let cov = mergedCov[covIdx]
                if uncX >= cov.0 && uncX < cov.1 {
                    uncX = max(uncX + 1, cov.1)
                    covIdx += 1
                    continue
                }
                if cov.0 > uncX {
                    spanEnd = min(spanEnd, cov.0)
                } else {
                    covIdx += 1
                    continue
                }
            }
            if spanEnd - uncX >= 24 {
                var segStart = -1
                var segLast = -1
                var transitions = 0
                var prev = raster.rgb(uncX, y)
                var x = uncX + 1
                while x < spanEnd {
                    let cur = raster.rgb(x, y)
                    if colorDistance(cur, prev) > 26 {
                        if segStart < 0 {
                            segStart = x
                            segLast = x
                            transitions = 1
                        } else if x - segLast <= 24 {
                            segLast = x
                            transitions += 1
                        } else {
                            if transitions >= 8 && (segLast - segStart) >= 24 {
                                pushSegment(y: y, x0: segStart, x1: segLast)
                            }
                            segStart = x
                            segLast = x
                            transitions = 1
                        }
                    }
                    prev = cur
                    x += 1
                }
                if segStart >= 0 && transitions >= 8 && (segLast - segStart) >= 24 {
                    pushSegment(y: y, x0: segStart, x1: segLast)
                }
            }
            uncX = spanEnd
        }
        y += stepY
    }

    for c in active where isRetirableValid(c) && finished.count < maxTotalClusters {
        finished.append(c)
    }
    guard !finished.isEmpty else { return [] }

    let valid: [(rect: PixelRect, textLike: Bool)] = finished.compactMap { c in
        let cw = c.x1 - c.x0 + 1
        let ch = c.y1 - c.y0 + 1
        guard ch >= 6, cw >= 28, c.rowHits >= minHits else { return nil }
        let rect = PixelRect(x: c.x0, y: c.y0, w: cw, h: ch)
        let aspect = Double(cw) / Double(ch)
        // [P1-3] 大型近似方形块：通过水平行间空白谷区分「多行密集正文段落（保留）」与「连续纹理照片/配图（丢弃）」
        var hasTextValleys = false
        if cw > 220 && ch > 220 && aspect < 1.35 {
            let valleys = horizontalTextValleys(raster, in: rect)
            guard valleys.count >= 2 else { return nil }
            hasTextValleys = true
        }
        // 单行形态应宽于高，避免孤立方形图标触发无谓重扫
        guard hasTextValleys || cw >= 48 || c.maxSegW >= Int(Double(ch) * 1.2) else { return nil }
        let isTextBand = hasTextValleys || aspect >= 1.5 || ch <= 120
        return (rect, isTextBand)
    }

    // 条状正文集群严格排在方形图形之前，同档内优先宽度更大者
    let ranked = valid.sorted { lhs, rhs in
        if lhs.textLike != rhs.textLike { return lhs.textLike }
        if lhs.rect.w != rhs.rect.w { return lhs.rect.w > rhs.rect.w }
        return (lhs.rect.w * lhs.rect.h) > (rhs.rect.w * rhs.rect.h)
    }
    return Array(ranked.prefix(maxClusters).map(\.rect))
}

/// 判断 `CGImage` 的每行步长是否紧密排布（非父大图的零拷贝 `cropping(to:)` 视图）。
@inline(__always)
func cgIsTightlyPacked(_ cg: CGImage) -> Bool {
    let bytesPerPixel = max(1, (cg.bitsPerPixel + 7) / 8)
    return cg.bytesPerRow <= cg.width * bytesPerPixel + 64
}

/// 安全地将 `cg` 中顶左坐标 `rect` 区域拷贝到独立紧致像素缓冲（可选整数倍放大，真实透明 PNG 统一铺中性灰底）。
/// - `[P0-SIGBUS / R2-P1-1]` 不向 Vision / CoreImage 传递非紧密步长的 `CGImage.cropping(to:)` 零拷贝视图（防 2K/4K 页对齐图末行步长越界 SIGBUS）；
/// - `[P1-4]` `scale == 1` 与 `Raster` 共享 20000×20000 / 40MP 上限（完整支持 6K Pro Display XDR `6016×3384`），`scale > 1` 超出 6000 时安全降回 `scale = 1` 而非返回 `nil`；全不透明紧致整图零拷贝直返。
func materializeCrop(_ cg: CGImage, rect: PixelRect, scale: Int = 1, hasTransparency: Bool? = nil) -> CGImage? {
    var effScale = max(1, scale)
    let needsAlphaComposite = hasTransparency ?? cgHasTransparentPixels(cg)
    let isTightlyPacked = cgIsTightlyPacked(cg)
    let isFull = rect.x == 0 && rect.y == 0 && rect.w == cg.width && rect.h == cg.height
    if isFull && effScale == 1 && !needsAlphaComposite && isTightlyPacked {
        return cg
    }
    if effScale > 1 && (rect.w * effScale > 6000 || rect.h * effScale > 6000) {
        effScale = 1
        if isFull && !needsAlphaComposite && isTightlyPacked { return cg }
    }
    let outW = rect.w * effScale
    let outH = rect.h * effScale
    guard outW > 0, outH > 0, outW <= 20_000, outH <= 20_000, outW * outH <= 40_000_000,
          let space = CGColorSpace(name: CGColorSpace.sRGB),
          let ctx = CGContext(
              data: nil, width: outW, height: outH, bitsPerComponent: 8, bytesPerRow: outW * 4, space: space,
              bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue
          ) else { return nil }
    if needsAlphaComposite {
        ctx.setFillColor(red: 0.5, green: 0.5, blue: 0.5, alpha: 1)
        ctx.fill(CGRect(x: 0, y: 0, width: outW, height: outH))
    }
    ctx.interpolationQuality = effScale > 1 ? .high : .none
    // CGContext 原点在左下；顶左 rect.bottom 对应左下 (cg.height - rect.bottom)
    let drawRect = CGRect(
        x: -rect.x * effScale,
        y: -(cg.height - rect.bottom) * effScale,
        width: cg.width * effScale,
        height: cg.height * effScale
    )
    ctx.draw(cg, in: drawRect)
    return ctx.makeImage()
}

/// `[R2-P1-1 / R3-P3-2]` 将 `--capture` 选区（顶左像素 `CGRect`）裁剪为独立紧密排布的 `CGImage`（`bytesPerRow == w * 4`），
/// 保留原显示器色彩空间与 alpha 供 PNG 落盘和 OCR 共用，彻底消除 2K/4K/5K 页对齐屏幕右底选区的 CoreImage `SIGBUS`。
func materializeCaptureCrop(_ screenImage: CGImage, cropRect: CGRect) -> CGImage? {
    guard cropRect.origin.x.isFinite, cropRect.origin.y.isFinite,
          cropRect.size.width.isFinite, cropRect.size.height.isFinite,
          cropRect.size.width > 0, cropRect.size.height > 0 else { return nil }
    let x = max(0, min(screenImage.width, Int(cropRect.origin.x.rounded(.down))))
    let y = max(0, min(screenImage.height, Int(cropRect.origin.y.rounded(.down))))
    let x2 = max(x, min(screenImage.width, Int(cropRect.maxX.rounded(.up))))
    let y2 = max(y, min(screenImage.height, Int(cropRect.maxY.rounded(.up))))
    let w = x2 - x
    let h = y2 - y
    guard w > 0, h > 0, w <= 20_000, h <= 20_000, w * h <= 40_000_000 else { return nil }
    let keepAlpha = cgHasAlpha(screenImage)
    let alphaBits: UInt32 = (keepAlpha ? CGImageAlphaInfo.premultipliedLast : CGImageAlphaInfo.noneSkipLast).rawValue
    let bitmapInfo = alphaBits | CGBitmapInfo.byteOrder32Big.rawValue
    let preferredSpace = (screenImage.colorSpace?.model == .rgb ? screenImage.colorSpace : nil)
        ?? CGColorSpace(name: CGColorSpace.sRGB)
    guard let space = preferredSpace else { return nil }
    let ctx = CGContext(
        data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w * 4,
        space: space, bitmapInfo: bitmapInfo
    ) ?? CGColorSpace(name: CGColorSpace.sRGB).flatMap {
        CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w * 4, space: $0, bitmapInfo: bitmapInfo)
    }
    guard let ctx else { return nil }
    ctx.interpolationQuality = .none
    let drawRect = CGRect(
        x: -x,
        y: -(screenImage.height - (y + h)),
        width: screenImage.width,
        height: screenImage.height
    )
    ctx.draw(screenImage, in: drawRect)
    return ctx.makeImage()
}

/// 将裁剪图按指定整数倍放大（或 `scale == 1` 时为透明 PNG 统一铺中性灰底），供阶段二小字补救使用。
/// `[P2-5]` 与 `Raster` 统一使用中性灰底 `(0.5, 0.5, 0.5)`，确保透明底黑字与透明底白字均高对比可读；不透明截图像素完全不受影响。
func upscaleCGImage(_ cg: CGImage, scale: Int) -> CGImage? {
    materializeCrop(cg, rect: PixelRect(x: 0, y: 0, w: cg.width, h: cg.height), scale: scale)
}

/// 沿选区四条边缘采样背景中位色，用于小区域截屏外扩留白，避免 Vision 在紧贴边界的 1×/2× 小图上漏字或切碎单行。
func sampleBorderBackground(_ raster: Raster) -> (r: UInt8, g: UInt8, b: UInt8) {
    let w = raster.width
    let h = raster.height
    guard w > 0, h > 0 else { return (245, 245, 245) }
    var rs: [UInt8] = []
    var gs: [UInt8] = []
    var bs: [UInt8] = []
    let stepX = max(1, w / 32)
    let stepY = max(1, h / 32)
    func sample(_ x: Int, _ y: Int) {
        let off = (y * w + x) * 4
        guard off + 2 < raster.bytes.count else { return }
        rs.append(raster.bytes[off])
        gs.append(raster.bytes[off + 1])
        bs.append(raster.bytes[off + 2])
    }
    var x = 0
    while x < w {
        sample(x, 0)
        if h > 1 { sample(x, h - 1) }
        x += stepX
    }
    var y = 1
    while y < h - 1 {
        sample(0, y)
        if w > 1 { sample(w - 1, y) }
        y += stepY
    }
    guard !rs.isEmpty else { return (245, 245, 245) }
    rs.sort(); gs.sort(); bs.sort()
    let mid = rs.count / 2
    return (rs[mid], gs[mid], bs[mid])
}

/// 将小选区四周外扩 `pad` 像素并按 `scale`（通常 2×）高质量放大，供 Vision 复读。
func padAndUpscaleForSmallCrop(_ cg: CGImage, raster: Raster, pad: Int, scale: Int) -> CGImage? {
    guard pad >= 0, scale >= 1, cg.width > 0, cg.height > 0 else { return nil }
    let outW = (cg.width + 2 * pad) * scale
    let outH = (cg.height + 2 * pad) * scale
    guard outW > 0, outH > 0, outW <= 4096, outH <= 4096 else { return nil }
    let colorSpace = CGColorSpace(name: CGColorSpace.sRGB) ?? CGColorSpaceCreateDeviceRGB()
    let bitmapInfo = CGImageAlphaInfo.premultipliedLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue
    guard let ctx = CGContext(
        data: nil, width: outW, height: outH, bitsPerComponent: 8,
        bytesPerRow: outW * 4, space: colorSpace, bitmapInfo: bitmapInfo
    ) else { return nil }
    let bg = sampleBorderBackground(raster)
    ctx.setFillColor(red: CGFloat(bg.r) / 255.0, green: CGFloat(bg.g) / 255.0, blue: CGFloat(bg.b) / 255.0, alpha: 1.0)
    ctx.fill(CGRect(x: 0, y: 0, width: outW, height: outH))
    ctx.interpolationQuality = .high
    ctx.draw(cg, in: CGRect(x: pad * scale, y: pad * scale, width: cg.width * scale, height: cg.height * scale))
    return ctx.makeImage()
}

/// 从带留白（`pad` 原始像素）的小图复读结果中提取候选行，并精确映射回原始裁剪图坐标系。
func extractPaddedCandidateLines(
    from request: VNRecognizeTextRequest,
    pad: Int,
    origWidth: Double,
    origHeight: Double,
    minConfidence: Float
) -> [OcrCandidateLine] {
    guard let results = request.results, origWidth > 0, origHeight > 0 else { return [] }
    let padD = Double(pad)
    let paddedW = origWidth + 2.0 * padD
    let paddedH = origHeight + 2.0 * padD

    var lines: [OcrCandidateLine] = []
    lines.reserveCapacity(results.count)
    for observation in results {
        guard let candidate = observation.topCandidates(1).first,
              candidate.confidence >= minConfidence else { continue }
        let box = observation.boundingBox
        let px = Double(box.origin.x) * paddedW
        let py = Double(1.0 - box.origin.y - box.size.height) * paddedH
        let pw = Double(box.size.width) * paddedW
        let ph = Double(box.size.height) * paddedH
        let ox = max(0.0, min(origWidth, px - padD))
        let oy = max(0.0, min(origHeight, py - padD))
        let ox2 = max(ox, min(origWidth, px + pw - padD))
        let oy2 = max(oy, min(origHeight, py + ph - padD))
        let ow = ox2 - ox
        let oh = oy2 - oy
        guard ow >= 1.0, oh >= 1.0, [ox, oy, ow, oh, Double(candidate.confidence)].allSatisfy({ $0.isFinite }) else { continue }

        let normBox = CGRect(
            x: ox / origWidth,
            y: 1.0 - (oy + oh) / origHeight,
            width: ow / origWidth,
            height: oh / origHeight
        )

        var words: [OcrWordBox] = []
        let text = candidate.string
        var cursor = text.startIndex
        while cursor < text.endIndex {
            var end = cursor
            while end < text.endIndex && !text[end].isWhitespace { end = text.index(after: end) }
            if end > cursor, let wordBox = try? candidate.boundingBox(for: cursor..<end) {
                let rect = wordBox.boundingBox
                let wx1 = max(0.0, min(origWidth, Double(rect.origin.x) * paddedW - padD))
                let wx2 = max(wx1, min(origWidth, Double(rect.origin.x + rect.size.width) * paddedW - padD))
                let wordW = wx2 - wx1
                if wx1.isFinite && wordW.isFinite && wordW > 0 {
                    words.append(OcrWordBox(text: String(text[cursor..<end]), x: wx1, w: wordW))
                }
            }
            cursor = end < text.endIndex ? text.index(after: end) : end
        }
        lines.append(OcrCandidateLine(
            text: text,
            normalizedBox: normBox,
            x: ox, y: oy, w: ow, h: oh,
            confidence: candidate.confidence,
            words: words
        ))
    }
    return lines
}

/// 统计候选行里的有效文字字符数（汉字、假名、谚文、拉丁、阿拉伯、泰文等字母），供小选区留白复读择优。
private func readableLetterCount(_ lines: [OcrCandidateLine]) -> Int {
    var count = 0
    for line in lines {
        for scalar in line.text.unicodeScalars {
            let cat = scalar.properties.generalCategory
            if cat == .uppercaseLetter || cat == .lowercaseLetter || cat == .titlecaseLetter || cat == .otherLetter {
                count += 1
            }
        }
    }
    return count
}

/// 对小区域或单行细条选区执行「同底留白 + 2× 放大」复读：
/// 解决 Apple Vision 在 1×/2× 紧贴边框小图、单字/短词按钮与细长单行上频繁返回空数组、截掉边字或把单行撕碎的问题。
private func runSmallCropPaddedPass(
    cg: CGImage,
    raster: Raster,
    thirdPassAllowed: Bool
) -> (lines: [OcrCandidateLine], pickedChinese: Bool, usedAutomatic: Bool)? {
    let pad = max(16, min(32, max(cg.width, cg.height) / 2))
    let scale = 2
    guard let paddedCG = padAndUpscaleForSmallCrop(cg, raster: raster, pad: pad, scale: scale) else {
        return nil
    }
    let origW = Double(cg.width)
    let origH = Double(cg.height)
    let state = ConcurrentOcrState()
    DispatchQueue.concurrentPerform(iterations: thirdPassAllowed ? 3 : 2) { idx in
        let handler = VNImageRequestHandler(cgImage: paddedCG, options: [:])
        switch idx {
        case 0:
            let req = makeTextRequest(languages: ["zh-Hans", "en-US"])
            if (try? handler.perform([req])) != nil {
                let all = extractPaddedCandidateLines(from: req, pad: pad, origWidth: origW, origHeight: origH, minConfidence: 0.0)
                let usable = all.filter { $0.confidence >= 0.3 }
                state.lock.lock()
                state.chineseAll = all
                state.chineseUsable = usable
                state.lock.unlock()
            }
        case 1:
            let req = makeTextRequest(languages: ["en-US", "zh-Hans"])
            if (try? handler.perform([req])) != nil {
                let usable = extractPaddedCandidateLines(from: req, pad: pad, origWidth: origW, origHeight: origH, minConfidence: 0.3)
                state.lock.lock()
                state.englishUsable = usable
                state.lock.unlock()
            }
        case 2:
            let req = makeTextRequest(languages: ["en-US", "zh-Hans"], automatic: true)
            let ok = (try? handler.perform([req])) != nil
            let usable = ok ? extractPaddedCandidateLines(from: req, pad: pad, origWidth: origW, origHeight: origH, minConfidence: 0.3) : nil
            state.lock.lock()
            state.autoPerformed = ok
            state.autoUsable = usable
            state.lock.unlock()
        default:
            break
        }
    }
    func passLine(_ item: OcrCandidateLine) -> PassLine {
        PassLine(text: item.text, box: item.normalizedBox, confidence: item.confidence)
    }
    guard let choice = chooseRecognitionChoice(chineseFirst: state.chineseUsable, englishFirst: state.englishUsable, line: passLine) else {
        return nil
    }
    var picked = choice.lines
    let pickedChinese = choice.pickedChinese
    var usedAuto = false
    if thirdPassAllowed && state.autoPerformed,
       let autoLines = state.autoUsable, !autoLines.isEmpty,
       hasForeignText(
           autoLines.map(passLine),
           imageHeight: origH * Double(scale),
           tiny: true,
           chineseFirst: (state.chineseAll ?? []).map(passLine),
           englishFirst: (state.englishUsable ?? []).map(passLine)
       ) {
        picked = autoLines
        usedAuto = true
    }
    return (picked, pickedChinese, usedAuto)
}

/// 从单次 Vision 请求提取候选行并映射回全图坐标（含逐词框与归一化框）。
func extractCandidateLines(
    from request: VNRecognizeTextRequest,
    crop: PixelRect,
    fullWidth: Double,
    fullHeight: Double,
    minConfidence: Float
) -> [OcrCandidateLine] {
    guard let results = request.results, fullWidth > 0, fullHeight > 0 else { return [] }
    let rx = Double(crop.x)
    let ry = Double(crop.y)
    let rw = Double(crop.w)
    let rh = Double(crop.h)
    let isFull = crop.x == 0 && crop.y == 0 && rw == fullWidth && rh == fullHeight

    var lines: [OcrCandidateLine] = []
    lines.reserveCapacity(results.count)
    for observation in results {
        guard let candidate = observation.topCandidates(1).first,
              candidate.confidence >= minConfidence else { continue }
        let box = observation.boundingBox
        let x = rx + Double(box.origin.x) * rw
        let y = ry + Double(1.0 - box.origin.y - box.size.height) * rh
        let w = Double(box.size.width) * rw
        let h = Double(box.size.height) * rh
        guard [x, y, w, h, Double(candidate.confidence)].allSatisfy({ $0.isFinite }) else { continue }

        let normBox = isFull
            ? box
            : CGRect(x: x / fullWidth, y: 1.0 - (y + h) / fullHeight, width: w / fullWidth, height: h / fullHeight)

        var words: [OcrWordBox] = []
        let text = candidate.string
        var cursor = text.startIndex
        while cursor < text.endIndex {
            var end = cursor
            while end < text.endIndex && !text[end].isWhitespace { end = text.index(after: end) }
            if end > cursor, let wordBox = try? candidate.boundingBox(for: cursor..<end) {
                let rect = wordBox.boundingBox
                let wordX = rx + Double(rect.origin.x) * rw
                let wordW = Double(rect.size.width) * rw
                if wordX.isFinite && wordW.isFinite {
                    words.append(OcrWordBox(text: String(text[cursor..<end]), x: wordX, w: wordW))
                }
            }
            cursor = end < text.endIndex ? text.index(after: end) : end
        }
        lines.append(OcrCandidateLine(
            text: text,
            normalizedBox: normBox,
            x: x, y: y, w: w, h: h,
            confidence: candidate.confidence,
            words: words
        ))
    }
    return lines
}

// MARK: - OCR 识别（内存 CGImage 并发多遍）

private final class AtomicCancelFlag: @unchecked Sendable {
    private let lock = NSLock()
    private var cancelled = false
    func cancel() { lock.lock(); cancelled = true; lock.unlock() }
    var isCancelled: Bool { lock.lock(); defer { lock.unlock() }; return cancelled }
}

private final class ConcurrentOcrState: @unchecked Sendable {
    let lock = NSLock()
    var chineseUsable: [OcrCandidateLine]?
    var chineseAll: [OcrCandidateLine]?
    var chineseErr: Error?
    var englishUsable: [OcrCandidateLine]?
    var englishErr: Error?
    var raster: Raster?
    var autoUsable: [OcrCandidateLine]?
    var autoPerformed = false
}

func makeTextRequest(languages: [String], automatic: Bool = false) -> VNRecognizeTextRequest {
    let request = VNRecognizeTextRequest()
    request.recognitionLevel = .accurate
    request.usesLanguageCorrection = true
    request.recognitionLanguages = languages
    request.automaticallyDetectsLanguage = automatic
    return request
}

struct OcrFailure: Error {
    let message: String
}

/// 在一组区域上执行指定语言的 Vision 识别，返回 `.success((usable, all, firstError))`；全部区域均抛错时透传底层 `Error`。
/// `[P3-3]` 使用 `OperationQueue(maxConcurrentOperationCount: 4)` 控并发，避免阻塞大量 GCD 全局线程池线程。
private func runVisionPass(
    cg: CGImage,
    regions: [OcrRegionSpec],
    languages: [String],
    automatic: Bool,
    operationQueue: OperationQueue,
    hasTransparency: Bool = false,
    cancelFlag: AtomicCancelFlag? = nil
) -> Result<(usable: [OcrCandidateLine], all: [OcrCandidateLine], firstError: Error?), Error> {
    let fullW = Double(cg.width)
    let fullH = Double(cg.height)
    guard !regions.isEmpty else { return .success(([], [], nil)) }

    // 单区且等于整图：直接跑原图，保持与旧路径逐字段、逐顺序一致
    if regions.count == 1 {
        let region = regions[0]
        guard let subCG = materializeCrop(cg, rect: region.crop, scale: 1, hasTransparency: hasTransparency) else {
            return .failure(OcrFailure(message: "子区域裁剪失败"))
        }
        final class SingleResultBox: @unchecked Sendable {
            var result: Result<(usable: [OcrCandidateLine], all: [OcrCandidateLine], firstError: Error?), Error> = .failure(OcrFailure(message: "识别已取消"))
        }
        let box = SingleResultBox()
        let group = DispatchGroup()
        group.enter()
        operationQueue.addOperation {
            defer { group.leave() }
            if cancelFlag?.isCancelled == true { return }
            let req = makeTextRequest(languages: languages, automatic: automatic)
            let handler = VNImageRequestHandler(cgImage: subCG, options: [:])
            do {
                try handler.perform([req])
                let all = extractCandidateLines(from: req, crop: region.crop, fullWidth: fullW, fullHeight: fullH, minConfidence: 0.0)
                let usable = all.filter { $0.confidence >= 0.3 }
                box.result = .success((usable, all, nil))
            } catch {
                box.result = .failure(error)
            }
        }
        group.wait()
        if cancelFlag?.isCancelled == true { return .failure(OcrFailure(message: "识别已取消")) }
        return box.result
    }

    final class RegionPassCollector: @unchecked Sendable {
        let lock = NSLock()
        var succeeded = 0
        var firstErr: Error?
        var usableCandidates: [RegionCandidate] = []
        var allCandidates: [RegionCandidate] = []
    }

    let collector = RegionPassCollector()
    let group = DispatchGroup()

    for region in regions {
        group.enter()
        operationQueue.addOperation {
            defer { group.leave() }
            if cancelFlag?.isCancelled == true { return }
            guard let subCG = materializeCrop(cg, rect: region.crop, scale: 1, hasTransparency: hasTransparency) else { return }
            let req = makeTextRequest(languages: languages, automatic: automatic)
            let handler = VNImageRequestHandler(cgImage: subCG, options: [:])
            do {
                try handler.perform([req])
                let all = extractCandidateLines(from: req, crop: region.crop, fullWidth: fullW, fullHeight: fullH, minConfidence: 0.0)
                let wrappedAll = all.map { line -> RegionCandidate in
                    let cx = line.x + line.w * 0.5
                    let cy = line.y + line.h * 0.5
                    let owner = cx >= Double(region.owner.x) && cx < Double(region.owner.right)
                        && cy >= Double(region.owner.y) && cy < Double(region.owner.bottom)
                    return RegionCandidate(line: line, interiorMargin: regionInteriorMargin(line, in: region), isOwner: owner)
                }
                let wrappedUsable = wrappedAll.filter { $0.line.confidence >= 0.3 }
                collector.lock.lock()
                collector.succeeded += 1
                collector.allCandidates.append(contentsOf: wrappedAll)
                collector.usableCandidates.append(contentsOf: wrappedUsable)
                collector.lock.unlock()
            } catch {
                collector.lock.lock()
                if collector.firstErr == nil { collector.firstErr = error }
                collector.lock.unlock()
            }
        }
    }
    group.wait()

    if cancelFlag?.isCancelled == true { return .failure(OcrFailure(message: "识别已取消")) }
    guard collector.succeeded > 0 else {
        return .failure(collector.firstErr ?? OcrFailure(message: "多区识别无结果"))
    }
    let mergedUsable = mergeRegionLines(collector.usableCandidates, fullWidth: fullW, fullHeight: fullH).filter { line in
        // [R2-P1-2] 阶段一多区：低置信行（<0.85）走完整乱码过滤；高置信行（>=0.85）仅拦截极端柱状图伪字（如 >=90% 竖笔字母且 <=6 种字母的 10+ 串或 4 连同字），绝不误杀真实正文
        if line.confidence < 0.85 {
            if isLikelyGibberishRescue(line.text) { return false }
        } else if isExtremeBarChartGibberish(line.text) {
            return false
        }
        let trimmed = line.text.trimmingCharacters(in: .whitespacesAndNewlines)
        // [P1-1] 仅过滤纯标点/圆点杂点（如角标 `•`），绝不误删独立 1–2 位数字行（如 `1`/`42`/`$9`/`8%`）
        if trimmed.count <= 2 && letterCounts(trimmed).all == 0 && !trimmed.contains(where: \.isNumber) { return false }
        return true
    }
    let mergedAll = mergeRegionLines(collector.allCandidates, fullWidth: fullW, fullHeight: fullH)
    return .success((mergedUsable, mergedAll, collector.firstErr))
}

@inline(__always)
private func clampPixel(_ value: Double) -> Int {
    Int(max(-1e7, min(1e7, value)))
}

/// `[P1-1]` 精准拦截柱状图/波形条/图标排上产生的低熵竖条字母幻觉（如 `allahbbhbbbohbhb...`、`kullullll`、`allanlll,`、`allalallll`、`lulell`、`doobooooooohold`、`balaholhoaalohnh`、`dolabdh nahı`）。
/// 绝不误杀常见英文 UI 标题（`Cloud Build`/`Local Build`/`Upload Audio`/`Load All Audio`/`Hello Abdullah`）、
/// 英文长词（`assassinations`/`defenselessness`）、德语三同字母词（`Bestellliste`/`Schifffahrt`）、CSS 色值（`#ffffff`）、URL 或罗马数字。
func isLikelyGibberishRescue(_ text: String) -> Bool {
    let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !trimmed.isEmpty else { return true }
    // 含汉字/假名/谚文/西里尔/阿拉伯/希腊等非拉丁字母时交由常规逻辑判断
    for scalar in trimmed.unicodeScalars {
        if scalar.value >= 0x0370 && CharacterSet.letters.contains(scalar) {
            return false
        }
    }

    func foldBarLettersLower(_ s: String) -> [Character] {
        let prefolded = String(s.map { ($0 == "ı" || $0 == "İ") ? "i" : $0 })
        return Array(prefolded.lowercased())
    }

    func isRomanNumeral(_ s: String) -> Bool {
        !s.isEmpty && s.allSatisfy { "IVXLCDM".contains($0) }
    }

    func isHexColor(_ s: String) -> Bool {
        guard s.hasPrefix("#"), (4...9).contains(s.count) else { return false }
        return s.dropFirst().allSatisfy { $0.isHexDigit }
    }

    func hasBarChartGibberishCluster(_ lower: String) -> Bool {
        const_bar_clusters.contains { lower.contains($0) }
    }
    let const_bar_clusters = [
        "bdh", "bhb", "dlb", "hbh", "hbl", "hdb", "hdh", "hlb", "hlh", "hnh",
        "lbd", "lbh", "ldb", "lhb", "lhl", "bhh", "dhh", "bbh", "bho", "hhb",
    ]

    func isBareDomainOrFile(_ raw: String) -> Bool {
        let stripped = raw.trimmingCharacters(in: CharacterSet.punctuationCharacters)
        guard let dotIdx = stripped.lastIndex(of: ".") else { return false }
        let left = stripped[..<dotIdx]
        let right = stripped[stripped.index(after: dotIdx)...]
        guard !left.isEmpty, (2...6).contains(right.count),
              left.last?.isLetter == true,
              right.allSatisfy({ $0.isASCII && $0.isLetter }) else { return false }
        let folded = String(foldBarLettersLower(stripped))
        return !hasBarChartGibberishCluster(folded)
    }

    func isGibberishWord(_ raw: String) -> Bool {
        let low = raw.lowercased()
        if low.hasPrefix("http://") || low.hasPrefix("https://") || low.hasPrefix("www.") || isHexColor(low) {
            return false
        }
        // [R2-P1-2 / R3-P3-3] 豁免裸域名/文件名（如 `bilibili.com`）、代码/路径标识符（`_`/`-`/`/`）与含数字词
        if raw.contains("_") || raw.contains("-") || raw.contains("/") || isBareDomainOrFile(raw) { return false }
        if raw.contains(where: \.isNumber) { return false }
        let letters = raw.unicodeScalars.filter { CharacterSet.letters.contains($0) }
        let n = letters.count
        guard n >= 5 else { return false }
        let pure = String(String.UnicodeScalarView(letters))
        if isRomanNumeral(pure) { return false }
        let lowerLetters = foldBarLettersLower(pure)
        let barAlpha = lowerLetters.filter { "abdhloui".contains($0) }.count
        let distinctStems = Set(lowerLetters.filter { "bdhl".contains($0) }).count

        var freq: [Character: Int] = [:]
        for ch in lowerLetters { freq[ch, default: 0] += 1 }

        // 规则 1：4+ 连同字母仅在重复字符属竖笔 `bhlid`（如 `kullullll`、`koooollll`）或整词 >=90% 竖条字母且含 >=2 种竖笔字母（如 `doobooooooohold`）时拦截；
        // 放行聊天拉长叹词（`Wooooooo`/`Nooooooo`/`Sooooooo`/`Yeeeeees`/`Hiiiiiii`/`Ohhhhhhh`/`Ahhhhhhh`/`Shhhhhhh`）；
        // 3 连同字母须属 `bhlod` 且 >=85% 柱图字母（放行德语 `Bestellliste`/`Ballladung`）
        var run = 1
        var maxRun = 1
        var maxRunChar: Character = lowerLetters[0]
        for i in 1..<lowerLetters.count {
            if lowerLetters[i] == lowerLetters[i - 1] {
                run += 1
                if run > maxRun || (run == maxRun && "bhlid".contains(lowerLetters[i]) && !"bhlid".contains(maxRunChar)) {
                    maxRun = run
                    maxRunChar = lowerLetters[i]
                }
            } else {
                run = 1
            }
        }
        let isStretchedInterjection = freq.count == 2 && distinctStems <= 1 && maxRun >= n - 2 && !"bdl".contains(maxRunChar)
        if !isStretchedInterjection {
            if maxRun >= 4 && ("bhlid".contains(maxRunChar) || (barAlpha * 10 >= n * 9 && distinctStems >= 2)) {
                return true
            }
            if maxRun == 3 && "bhlod".contains(maxRunChar) && barAlpha * 20 >= n * 17 {
                return true
            }
        }

        // 规则 2：低熵竖条柱状图幻觉单串（须含 >=2 种竖笔字母 `{b,d,h,l}`，放行 `Hahahahaha` 等单辅音笑声与 `Hullabaloo`/`Hallelujah`）：
        // - 10+ 字母、<=5 种字母且 >=90% 属 `{a,b,d,h,l,o,u,i}`（拦截 `dolaoaohoh.`/`lahanoollhh`）；
        // - 或 12+ 字母、<=6 种字母且 >=84% 属 `{a,b,d,h,l,o,u,i}`（拦截 `balaholhoaalohnh`/`dolohnhohahnh`/`allahabadhool`）；
        // - 或 10+ 字母、>=85% 属 `{a,b,d,h,l,o,u,i}` 且含不可能柱图辅音簇（拦截 `dabohohnhohholhı`/`badodolhalohnh`）
        if distinctStems >= 2 && n >= 10 && freq.count <= 5 && barAlpha * 10 >= n * 9 {
            return true
        }
        if distinctStems >= 2 && n >= 12 && freq.count <= 6 && barAlpha * 25 >= n * 21 {
            return true
        }
        if n >= 10 && barAlpha * 20 >= n * 17 && hasBarChartGibberishCluster(String(lowerLetters)) {
            return true
        }
        // 规则 3：6+ 字母词仅含 <=3 种字母，且主导竖笔画字符（l/i/b/h/d）占比 >= 60%（如 `lulell`，放行 `Hiiiiiii`/`Ohhhhhhh` 等双字母叹词）
        if !isStretchedInterjection && n >= 6 && freq.count <= 3,
           let top = freq.max(by: { $0.value < $1.value }),
           "libhd".contains(top.key),
           top.value * 5 >= n * 3 {
            return true
        }
        return false
    }

    let tokens = trimmed.split(whereSeparator: { $0.isWhitespace }).map(String.init)
    if tokens.count == 1 {
        return isGibberishWord(tokens[0])
    }
    let longTokens = tokens.filter { tok in
        tok.unicodeScalars.filter { CharacterSet.letters.contains($0) }.count >= 4
    }
    if !longTokens.isEmpty && longTokens.allSatisfy({ isGibberishWord($0) }) {
        return true
    }
    let compact = trimmed.filter { !$0.isWhitespace }
    if compact.count >= 12 {
        // [R2-P1-2 / R3-P3-3] 豁免纯数字/编号串（`1111 1111 1111`）且不把小写 `i` 算进竖条符（放行 `Bilibili Bilibili`）
        let digitCount = compact.filter(\.isNumber).count
        if digitCount * 4 < compact.count {
            let barChars = compact.filter { "lI|1!bh".contains($0) }.count
            let distinct = Set(compact.lowercased()).count
            if barChars * 10 >= compact.count * 7 && distinct <= 4 {
                return true
            }
        }
    }
    // 规则 4：2–3 词短串须同时满足「>=85% 柱图竖条字母 + 含不可能柱图辅音簇」（精准拦截 `dolabdh nahı`，绝不因土耳其语合法字母 `ı` 误杀 `Alındı, halloldu`/`Adalı halı buldu`）
    if tokens.count <= 3 {
        let foldedLower = String(foldBarLettersLower(trimmed))
        if hasBarChartGibberishCluster(foldedLower) {
            let allLetters = Array(foldedLower).filter { ch in
                ch.unicodeScalars.allSatisfy { CharacterSet.letters.contains($0) }
            }
            if allLetters.count >= 10 {
                let barAlpha = allLetters.filter { "abdhloui".contains($0) }.count
                if barAlpha * 20 >= allLetters.count * 17 {
                    return true
                }
            }
        }
    }
    return false
}

/// `[R2-P1-2 / R3-P3-2]` 阶段一高置信（`confidence >= 0.85`）专用极端柱状图乱码拦截（数学严格子集：必先满足 `isLikelyGibberishRescue`）：
/// 仅拦截极高重复度 / 低熵多竖笔柱状图单串（如 `dolaoaohoh.`、`lahanoollhh`、`dabohohnhohholhı`、`badodolhalohnh`、`kullullll`、`doobooooooohold`），
/// 绝不误杀正常词、罗马数字、聊天表达（`Hahahahaha`/`Wooooooo`/`Hiiiiiii`/`Ohhhhhhh`）、`Hullabaloo`、域名、数字编号、标识符或任何常规多词标题。
func isExtremeBarChartGibberish(_ text: String) -> Bool {
    guard isLikelyGibberishRescue(text) else { return false }
    let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !trimmed.isEmpty else { return true }
    let tokens = trimmed.split(whereSeparator: { $0.isWhitespace }).map(String.init)
    guard tokens.count == 1 else { return false }
    let raw = tokens[0]
    let low = raw.lowercased()
    if low.hasPrefix("http://") || low.hasPrefix("https://") || low.hasPrefix("www.") || raw.hasPrefix("#")
        || raw.contains("_") || raw.contains("-") || raw.contains("/") || raw.contains(where: \.isNumber) {
        return false
    }
    let extremeClusters = [
        "bdh", "bhb", "dlb", "hbh", "hbl", "hdb", "hdh", "hlb", "hlh", "hnh",
        "lbd", "lbh", "ldb", "lhb", "lhl", "bhh", "dhh", "bbh", "bho", "hhb",
    ]
    let letters = raw.unicodeScalars.filter { CharacterSet.letters.contains($0) }
    let n = letters.count
    guard n >= 8 else { return false }
    let pure = String(String.UnicodeScalarView(letters))
    let prefolded = String(pure.map { ($0 == "ı" || $0 == "İ") ? "i" : $0 })
    let lowerLetters: [Character] = Array(prefolded.lowercased())
    let barAlpha = lowerLetters.filter { "abdhloui".contains($0) }.count
    let distinctStems = Set(lowerLetters.filter { "bdhl".contains($0) }).count
    var run = 1
    var maxRun = 1
    var maxRunChar: Character = lowerLetters[0]
    for i in 1..<lowerLetters.count {
        if lowerLetters[i] == lowerLetters[i - 1] {
            run += 1
            if run > maxRun || (run == maxRun && "bhlid".contains(lowerLetters[i]) && !"bhlid".contains(maxRunChar)) {
                maxRun = run
                maxRunChar = lowerLetters[i]
            }
        } else {
            run = 1
        }
    }
    if maxRun >= 4 && ("bhlid".contains(maxRunChar) || (barAlpha * 10 >= n * 9 && distinctStems >= 2)) {
        return true
    }
    let distinct = Set(lowerLetters).count
    if distinctStems >= 2 && ((n >= 10 && distinct <= 5 && barAlpha * 10 >= n * 9) || (n >= 12 && distinct <= 6 && barAlpha * 25 >= n * 21)) {
        return true
    }
    let foldedStr = String(lowerLetters)
    return n >= 10 && barAlpha * 20 >= n * 17 && extremeClusters.contains { foldedStr.contains($0) }
}

/// `[P2-4]` 将垂直相邻且水平范围重叠的宽松行距未覆盖集群合批为 `<= maxBatchH` 的批次，
/// 避免 28–40 行 4K 宽松行距全漏页被 `maxClusters` 截断丢弃尾部短行，并大幅减少 Vision 调用次数。
func batchUncoveredClusters(_ clusters: [PixelRect], maxGapY: Int = 64, maxBatchH: Int = 240) -> [PixelRect] {
    guard clusters.count >= 2 else { return clusters }
    let sorted = clusters.sorted { a, b in
        if a.y != b.y { return a.y < b.y }
        return a.x < b.x
    }
    var batches: [PixelRect] = []
    for c in sorted {
        var merged = false
        for i in batches.indices.reversed() {
            let b = batches[i]
            let gapY = c.y - b.bottom
            guard gapY >= -8 && gapY <= maxGapY else { continue }
            let newTop = min(b.y, c.y)
            let newBot = max(b.bottom, c.bottom)
            guard newBot - newTop <= maxBatchH else { continue }
            // [R2-P2-5] 宽窄混批仅在左缘对齐（<=80px）时放行，既允许超宽段落吸收段末短行防 24 片截断，又不把全宽顶栏与远端侧栏卡片错并
            let crossWideNarrow = (b.w > 1800) != (c.w > 1800)
            if crossWideNarrow && abs(b.x - c.x) > 80 { continue }
            let hOv = min(b.right, c.right) - max(b.x, c.x)
            let minW = min(b.w, c.w)
            guard hOv > 0 && (hOv * 4 >= minW || abs(b.x - c.x) <= 80) else { continue }
            let newLeft = min(b.x, c.x)
            let newRight = max(b.right, c.right)
            batches[i] = PixelRect(x: newLeft, y: newTop, w: newRight - newLeft, h: newBot - newTop)
            merged = true
            break
        }
        if !merged {
            batches.append(c)
        }
    }
    return batches
}

/// 将较高的多行集群沿干净水平空白谷切成 `<= maxSliceH` 的子条（不截穿文字行），让小字段落也能走 2× 放大补救。
func buildRescueSlices(_ raster: Raster, cluster: PixelRect, maxSliceH: Int = 240) -> [PixelRect] {
    guard cluster.h > maxSliceH else { return [cluster] }
    let valleys = horizontalTextValleys(raster, in: cluster)
    var slices: [PixelRect] = []
    var curTop = cluster.y
    while curTop < cluster.bottom {
        let remaining = cluster.bottom - curTop
        if remaining <= maxSliceH {
            slices.append(PixelRect(x: cluster.x, y: curTop, w: cluster.w, h: remaining))
            break
        }
        let targetBot = curTop + maxSliceH
        if let cutY = valleys.last(where: { $0 >= curTop + 40 && $0 <= targetBot }) {
            slices.append(PixelRect(x: cluster.x, y: curTop, w: cluster.w, h: cutY - curTop))
            curTop = cutY
        } else {
            let cutY = min(cluster.bottom, targetBot)
            slices.append(PixelRect(x: cluster.x, y: curTop, w: cluster.w, h: cutY - curTop))
            curTop = max(curTop + 60, cutY - 32)
        }
        if slices.count >= 24 { break }
    }
    return slices.isEmpty ? [cluster] : slices
}

/// 在单个阶段二切片上执行 Vision 识别：
/// - 窄/中宽切片（`crop.w <= 1800`）单次裁剪，`crop.h < 280` 自动 2× 放大；
/// - 超宽切片（`crop.w > 1800`）：矮单行（`crop.h <= 100`）先直跑零接缝，覆盖率不足 85% 或多行超宽块（`crop.h > 100`）
///   拆成重叠水平瓦片（单瓦片 `<= 1600px`，重叠 `280px`）并行识别后用 `stitchHorizontalLines` 无重复跨缝拼接。
private func recognizeRescueSlice(
    cg: CGImage,
    slice: PixelRect,
    raster: Raster,
    languages: [String],
    automatic: Bool,
    fullW: Double,
    fullH: Double,
    operationQueue: OperationQueue,
    hasTransparency: Bool = false
) -> [OcrCandidateLine] {
    guard let crop = raster.clip(PixelRect(
        x: slice.x - 28, y: slice.y - 18,
        w: slice.w + 56, h: slice.h + 36
    )) else { return [] }

    func runSingleCrop(_ rect: PixelRect, allowUpscale: Bool) -> [OcrCandidateLine] {
        let scale = (allowUpscale && rect.h < 280 && rect.w <= 2800) ? 2 : 1
        guard let inputCG = materializeCrop(cg, rect: rect, scale: scale, hasTransparency: hasTransparency) else { return [] }
        let req = makeTextRequest(languages: languages, automatic: automatic)
        let handler = VNImageRequestHandler(cgImage: inputCG, options: [:])
        guard (try? handler.perform([req])) != nil else { return [] }
        let found = extractCandidateLines(from: req, crop: rect, fullWidth: fullW, fullHeight: fullH, minConfidence: 0.3)
        let regionSpec = OcrRegionSpec(
            crop: rect, owner: rect,
            cutsTop: rect.y > 0, cutsBottom: rect.bottom < cg.height,
            cutsLeft: rect.x > 0, cutsRight: rect.right < cg.width
        )
        return found.filter { !(regionInteriorMargin($0, in: regionSpec) < 2.0 && $0.h < 80.0) }
    }

    if crop.w <= 1800 {
        return runSingleCrop(crop, allowUpscale: true)
    }

    // 超宽矮条（单/双行）先尝试整条直跑，覆盖率 >= 85% 则免拼接直出
    if crop.h <= 100 {
        let direct = runSingleCrop(crop, allowUpscale: crop.w <= 2800)
        if !direct.isEmpty {
            let minX = direct.map(\.x).min() ?? 0
            let maxR = direct.map { $0.x + $0.w }.max() ?? 0
            if (maxR - minX) >= Double(max(1, slice.w)) * 0.85 {
                return direct
            }
        }
    }

    // 超宽多行块（如 3840×780 宽矮图）或直跑覆盖不全的超宽单行：拆成重叠水平瓦片并行识别 + 跨缝拼接
    let cols = min(4, max(2, Int(ceil(Double(crop.w) / 1400.0))))
    let overlapHalf = 140
    var tiles: [OcrRegionSpec] = []
    for col in 0..<cols {
        let ownLeft = crop.x + (crop.w * col) / cols
        let ownRight = crop.x + (crop.w * (col + 1)) / cols
        let tileLeft = col == 0 ? crop.x : max(crop.x, ownLeft - overlapHalf)
        let tileRight = col == cols - 1 ? crop.right : min(crop.right, ownRight + overlapHalf)
        let ownerRect = PixelRect(x: ownLeft, y: crop.y, w: max(1, ownRight - ownLeft), h: crop.h)
        let tileRect = PixelRect(x: tileLeft, y: crop.y, w: max(1, tileRight - tileLeft), h: crop.h)
        tiles.append(OcrRegionSpec(
            crop: tileRect, owner: ownerRect,
            cutsTop: crop.y > 0, cutsBottom: crop.bottom < cg.height,
            cutsLeft: col > 0 || crop.x > 0, cutsRight: col < cols - 1 || crop.right < cg.width
        ))
    }

    final class TileCollector: @unchecked Sendable {
        let lock = NSLock()
        var candidates: [RegionCandidate] = []
    }
    let collector = TileCollector()
    let group = DispatchGroup()
    for tile in tiles {
        group.enter()
        operationQueue.addOperation {
            defer { group.leave() }
            let scale = (tile.crop.h < 280 && tile.crop.w <= 1800) ? 2 : 1
            guard let inputCG = materializeCrop(cg, rect: tile.crop, scale: scale, hasTransparency: hasTransparency) else { return }
            let req = makeTextRequest(languages: languages, automatic: automatic)
            let handler = VNImageRequestHandler(cgImage: inputCG, options: [:])
            guard (try? handler.perform([req])) != nil else { return }
            let found = extractCandidateLines(from: req, crop: tile.crop, fullWidth: fullW, fullHeight: fullH, minConfidence: 0.3)
            let wrapped = found.map { line -> RegionCandidate in
                let cx = line.x + line.w * 0.5
                let cy = line.y + line.h * 0.5
                let isOwner = cx >= Double(tile.owner.x) && cx < Double(tile.owner.right)
                    && cy >= Double(tile.owner.y) && cy < Double(tile.owner.bottom)
                // 水平接缝边（cutsLeft/cutsRight）由 stitchHorizontalLines 负责跨缝拼接，不能把跨缝行的内部边距当上下截断残片丢掉
                let vertOnly = OcrRegionSpec(
                    crop: tile.crop, owner: tile.owner,
                    cutsTop: tile.cutsTop, cutsBottom: tile.cutsBottom,
                    cutsLeft: false, cutsRight: false
                )
                return RegionCandidate(line: line, interiorMargin: regionInteriorMargin(line, in: vertOnly), isOwner: isOwner)
            }
            collector.lock.lock()
            collector.candidates.append(contentsOf: wrapped)
            collector.lock.unlock()
        }
    }
    group.wait()

    // [P1-2] 水平瓦片直接带 `allowGeometricFallback: true` 进入 mergeRegionLines（交错跨缝片段不被提前丢弃，直接无重复拼接）
    return mergeRegionLines(collector.candidates, fullWidth: fullW, fullHeight: fullH, allowGeometricFallback: true)
}

/// 判断一条阶段一识别框是否属于「纵跨多行小字表格列产生的可疑窄高误识框」（如 4K 表格整列被读成 `П!!!!!!` / `ПП!!` / `.. ...`）。
/// 这类框在阶段二不遮挡像素扫描、也不拦掉下方救回的横排格；仅当阶段二在其内实际救回 `>=2` 行横排内容（或框本身纯标点无字无数字、或被更高置信单框替代）时才替换移除，
/// 真实竖排中日文正文（`counts.han + counts.foreign >= 3` 且字母为主）或有效旋转坐标轴标题不会被误删。
func isSuspiciousTallColumnBox(_ line: OcrCandidateLine) -> Bool {
    guard line.h >= 60.0, line.h > line.w * 1.6 else { return false }
    let trimmed = line.text.trimmingCharacters(in: .whitespacesAndNewlines)
    let counts = letterCounts(trimmed)
    let hasDigit = trimmed.contains(where: \.isNumber)
    // 1) 纯标点/杂点窄高框（如 `.. ...`、`!!!!`），无论置信度高低均不可信
    if counts.all == 0 && !hasDigit {
        return true
    }
    guard line.confidence <= 0.52 else { return false }
    let nonspaceScalars = trimmed.unicodeScalars.filter { !CharacterSet.whitespacesAndNewlines.contains($0) }
    let alnumScalars = nonspaceScalars.filter { CharacterSet.letters.contains($0) || CharacterSet.decimalDigits.contains($0) }
    // 2) 低置信（<=0.52）且标点占比 >= 50%、或乱码/方框字、或非 CJK/谚文竖条幻觉：
    //    - 1–2 种极低熵字符（如 `III`/`ПП`）
    //    - 4+ 字符且属 ASCII 混大小写竖条组合（如 `MIlI`，不误杀正常旋转轴标签 `Line`/`Limit`/`Minimum`/`Min`/`Max`/`USD`）
    //      或全大写/低熵西里尔竖笔组合（如 `ПІНІ`/`ПІШЕ`/`ПИЛИНІ`/`ШИННІ`，不误杀俄文词 `Тонн`/`Линия`、日文 `サイズ`、韩文 `합계`）
    if !nonspaceScalars.isEmpty && alnumScalars.count * 2 <= nonspaceScalars.count {
        return true
    }
    let hasCjkOrHangul = trimmed.unicodeScalars.contains { scalar in
        isHan(scalar)
            || (0x3040...0x30FF).contains(scalar.value)
            || (0x31F0...0x31FF).contains(scalar.value)
            || (0xFF66...0xFF9F).contains(scalar.value)
            || (0x1100...0x11FF).contains(scalar.value)
            || (0x3130...0x318F).contains(scalar.value)
            || (0xAC00...0xD7AF).contains(scalar.value)
    }
    if !hasCjkOrHangul && !alnumScalars.isEmpty {
        let rawAlnumStr = String(String.UnicodeScalarView(alnumScalars))
        let lowerAlnumStr = rawAlnumStr.lowercased()
        let distinctAlnum = Set(lowerAlnumStr).count
        if distinctAlnum <= 2 {
            return true
        }
        if alnumScalars.count >= 4 {
            let asciiBarCount = lowerAlnumStr.filter { "il1mnh".contains($0) }.count
            let hasInternalUpper = rawAlnumStr.dropFirst().contains(where: \.isUppercase)
            let hasLower = rawAlnumStr.contains(where: \.isLowercase)
            let isAsciiMixedCaseBar = distinctAlnum <= 3
                && asciiBarCount * 4 >= lowerAlnumStr.count * 3
                && hasInternalUpper && hasLower
            let cyrBarCount = lowerAlnumStr.filter { "пиншілцщ".contains($0) }.count
            let hasSquareLeg = lowerAlnumStr.contains("п") || lowerAlnumStr.contains("ш")
            let isAllUpper = alnumScalars.allSatisfy { CharacterSet.uppercaseLetters.contains($0) || CharacterSet.decimalDigits.contains($0) }
            let isCyrillicBar = hasSquareLeg
                && cyrBarCount * 4 >= lowerAlnumStr.count * 3
                && (isAllUpper || hasInternalUpper)
                && (distinctAlnum <= 3 || lowerAlnumStr.contains("і"))
            if isAsciiMixedCaseBar || isCyrillicBar {
                return true
            }
        }
    }
    if isLikelyGibberishRescue(trimmed) || isAllBoxLike(trimmed) {
        return true
    }
    // 3) 极低置信（<=0.35）且非真竖排 CJK/外文正文（<3 个汉字/假名/谚文等非拉丁字母）
    return line.confidence <= 0.35 && (counts.han + counts.foreign) < 3
}

/// `[R4-P1-1 / R4-P2-2]` 判断宽幅阶段一裁剪区（`maxRegionCropW >= 2200`）中的短小识别框是否属于
/// 1× 大图下低于 Vision 清晰分辨率的极小字号单元格（如 2.5K/4K 11–14px 表格里的 `Green coal`、`dres`、`CS216 6*`、`8$203 59`）。
/// 按框内逐行横向笔画跳变（`>= 2` 次）量出最大连续笔画纵高（桥接 1px 点画间隙），与背景色/表格实线无关；
/// 仅当实际笔画纵高 `4..14px` 时标记为待阶段二 2× 复核（含 macOS CoreText 14px 粗体带欧陆小数逗号下伸的 14px 笔画高度；配合 `shouldPreserveMicroStage1` 语义守卫，未产出更优结果时原框完整保留，单调不降）。
func isUnderResolvedWideMicroBox(_ line: OcrCandidateLine, in raster: Raster, maxRegionCropW: Int) -> Bool {
    guard maxRegionCropW >= 2200 else { return false }
    guard line.w <= 140.0, line.h <= 40.0, line.w >= line.h * 0.7 else { return false }
    let x0 = max(0, min(raster.width - 1, clampPixel(line.x.rounded(.down))))
    let y0 = max(0, min(raster.height - 1, clampPixel(line.y.rounded(.down))))
    let x1 = max(x0 + 1, min(raster.width, clampPixel((line.x + line.w).rounded(.up))))
    let y1 = max(y0 + 1, min(raster.height, clampPixel((line.y + line.h).rounded(.up))))
    guard x1 - x0 >= 8, y1 - y0 >= 4 else { return false }

    var curStart = -1
    var curEnd = -1
    var blankGap = 0
    var maxBandH = 0
    for y in y0..<y1 {
        var transitions = 0
        var prev = raster.rgb(x0, y)
        var x = x0 + 1
        while x < x1 {
            let cur = raster.rgb(x, y)
            if colorDistance(cur, prev) > 26 {
                transitions += 1
                if transitions >= 2 { break }
            }
            prev = cur
            x += 1
        }
        if transitions >= 2 {
            if curStart < 0 { curStart = y }
            curEnd = y
            blankGap = 0
            maxBandH = max(maxBandH, curEnd - curStart + 1)
        } else if curStart >= 0 {
            blankGap += 1
            if blankGap > 1 {
                curStart = -1
                curEnd = -1
                blankGap = 0
            }
        }
    }
    return maxBandH >= 4 && maxBandH <= 14
}

/// `[R7-P1-1]` 校验含内部空白的纯数值本体是否符合国际/欧陆千位空格分组规范（如 `1 245,13`、`1 245 678,90`、`1 245`、`1 245.13`），
/// 同时严格拒绝图表纯整数刻度并排（`20 40`、`0 50 100`、`100 200`、`200 400 600`）、游离减号区间（`10 - 20`）与破损空格数字（`C$268 90`、`12 34 €`）。
private func isValidSpaceGroupedNumericCore(
    _ core: String,
    hasTypedContext: Bool,
    hadLeadingSign: Bool
) -> Bool {
    let groups = core.split(whereSeparator: { $0.isWhitespace }).map(String.init)
    if groups.count <= 1 { return true }
    guard groups.count <= 4 else { return false }

    var firstGroup = groups[0]
    if let firstCh = firstGroup.first, "+-−".contains(firstCh) {
        guard !hadLeadingSign else { return false }
        firstGroup = String(firstGroup.dropFirst())
    }
    guard !firstGroup.isEmpty,
          firstGroup.count <= 3,
          firstGroup.first != "0",
          firstGroup.allSatisfy({ $0.isASCII && $0.isNumber }) else {
        return false
    }

    if groups.count >= 3 {
        for mid in groups[1..<(groups.count - 1)] {
            guard mid.count == 3, mid.allSatisfy({ $0.isASCII && $0.isNumber }) else {
                return false
            }
        }
    }

    let lastGroup = groups[groups.count - 1]
    var hasDecimal = false
    if let sepIdx = lastGroup.firstIndex(where: { $0 == "." || $0 == "," }) {
        let intPart = lastGroup[..<sepIdx]
        let fracPart = lastGroup[lastGroup.index(after: sepIdx)...]
        guard intPart.count == 3,
              intPart.allSatisfy({ $0.isASCII && $0.isNumber }),
              !fracPart.isEmpty,
              fracPart.count <= 6,
              fracPart.allSatisfy({ $0.isASCII && $0.isNumber }) else {
            return false
        }
        hasDecimal = true
    } else {
        guard lastGroup.count == 3, lastGroup.allSatisfy({ $0.isASCII && $0.isNumber }) else {
            return false
        }
    }

    // 防止 `100 200` / `200 400 600` 类纯整数图表刻度被误当成千位分组：须具备币种、单位、百分号或小数部分
    return hasTypedContext || hasDecimal
}

/// `[R6-P1-1 / R7-P1-1]` 将单格内的复合多值数值（如促销价+折扣 `$12.13 -10%` / `$12.13-10%` / `$12.13 - 10%` / `$12.13 (-10%)` / `A$84.57 -50%` / `€45.00 +15%` / `1 245,13 € -10%`）
/// 拆分为独立数值片段，同时保持单一数值（含冲突串 `$164.34%` / `$-12.50%` / `$ 164.34 %`、ISO 日期 `2026-11-28`、千位空格分组金额 `1 245,13 €`、带空格币种 `R$ 125.13` / `125.13 ₽` / `250 g`）不被错误拆散。
func splitCompoundNumericParts(_ text: String) -> [String] {
    let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !trimmed.isEmpty else { return [] }
    let currencySymbols: Set<UnicodeScalar> = Set("$€£¥₹₩₽฿₫₴₺₪₱₦¢".unicodeScalars)
    let trailingUnitTokens: Set<String> = ["%", "g", "m", "l", "s", "h", "d", "k", "x", "L", "K", "M", "B", "T", "W", "V", "A", "J", "N", "C", "F", "X", "°C", "°F", "元", "块", "円", "원"]
    let leadingSignTokens: Set<String> = ["+", "-", "−", "±", "≤", "≥", "<", ">", "<=", ">=", "≈", "≠"]

    func hasCurrency(_ s: String) -> Bool {
        s.unicodeScalars.contains { currencySymbols.contains($0) }
    }
    func isCurrencyPrefixOnly(_ s: String) -> Bool {
        if s.unicodeScalars.count == 1, let first = s.unicodeScalars.first, currencySymbols.contains(first) {
            return true
        }
        let chars = Array(s)
        if chars.count == 2, chars[0].isASCII && chars[0].isUppercase, chars[1] == "$" { return true }
        if chars.count == 3, chars[0].isASCII && chars[0].isUppercase, chars[1].isASCII && chars[1].isUppercase, chars[2] == "$" { return true }
        return false
    }
    // 判断 `prev` + `tok` 是否为千位空格分组的连续段（如 `1` + `245,13`、`$1` + `245.13`、`1 245` + `678,90€`）
    func canJoinThousandsGroup(prev: String, next tok: String) -> Bool {
        var p = prev.trimmingCharacters(in: .whitespaces)
        guard !p.isEmpty, !p.contains("."), !p.contains(","), !p.contains("%"), !p.contains("("), !p.contains(")") else {
            return false
        }
        // 剥离可选前导符号与币种前缀
        for two in ["<=", ">=", "!=", "~="] {
            if p.hasPrefix(two) { p = String(p.dropFirst(2)).trimmingCharacters(in: .whitespaces); break }
        }
        if let f = p.first, "≤≥±<>+-−≈≠".contains(f) {
            p = String(p.dropFirst()).trimmingCharacters(in: .whitespaces)
        }
        let pc = Array(p)
        if pc.count >= 3, pc[0].isASCII && pc[0].isUppercase, pc[1] == "$" {
            p = String(pc.dropFirst(2)).trimmingCharacters(in: .whitespaces)
        } else if pc.count >= 4, pc[0].isASCII && pc[0].isUppercase, pc[1].isASCII && pc[1].isUppercase, pc[2] == "$" {
            p = String(pc.dropFirst(3)).trimmingCharacters(in: .whitespaces)
        } else if let fs = p.unicodeScalars.first, currencySymbols.contains(fs) {
            p = String(p.unicodeScalars.dropFirst()).trimmingCharacters(in: .whitespaces)
        }
        if let f = p.first, "+-−".contains(f) {
            p = String(p.dropFirst()).trimmingCharacters(in: .whitespaces)
        }
        guard !p.isEmpty else { return false }
        let pGroups = p.split(whereSeparator: { $0.isWhitespace }).map(String.init)
        guard pGroups.count >= 1, pGroups.count <= 3 else { return false }
        guard !pGroups[0].isEmpty, pGroups[0].count <= 3, pGroups[0].first != "0", pGroups[0].allSatisfy({ $0.isASCII && $0.isNumber }) else {
            return false
        }
        if pGroups.count >= 2 {
            for g in pGroups[1...] {
                guard g.count == 3, g.allSatisfy({ $0.isASCII && $0.isNumber }) else { return false }
            }
        }
        // 校验右侧千位组：须以精确 3 位 ASCII 数字起始，后接空 / `[.,]\d{1..6}` / 尾随单币种或紧连折扣（如 `245.13-10%`、`245,13€-10%`、`245,13€(-10%)`）
        var n = tok
        if n.hasSuffix(")"), let openIdx = n.firstIndex(of: "("), openIdx > n.startIndex {
            let tail = String(n[openIdx...])
            if tail.contains("%") || hasCurrency(tail) {
                n = String(n[..<openIdx])
            }
        } else if let slashIdx = n.firstIndex(of: "/"), slashIdx > n.startIndex {
            let tail = String(n[n.index(after: slashIdx)...])
            if tail.hasSuffix("%") || hasCurrency(tail) {
                n = String(n[..<slashIdx])
            }
        } else {
            let nc = Array(n)
            if nc.count >= 5 {
                for idx in 3..<(nc.count - 1) {
                    if "+-−±".contains(nc[idx]) {
                        let tail = String(nc[idx...])
                        if tail.hasSuffix("%") || hasCurrency(tail) {
                            n = String(nc[..<idx])
                            break
                        }
                    }
                }
            }
        }
        // 剥离可选尾随单币号（如 `245,13€`）
        if let lastSc = n.unicodeScalars.last, currencySymbols.contains(lastSc), n.unicodeScalars.count >= 4 {
            n = String(n.unicodeScalars.dropLast())
        }
        if let sepIdx = n.firstIndex(where: { $0 == "." || $0 == "," }) {
            let intPart = n[..<sepIdx]
            let fracPart = n[n.index(after: sepIdx)...]
            return intPart.count == 3
                && intPart.allSatisfy({ $0.isASCII && $0.isNumber })
                && !fracPart.isEmpty && fracPart.count <= 6
                && fracPart.allSatisfy({ $0.isASCII && $0.isNumber })
        }
        return n.count == 3 && n.allSatisfy({ $0.isASCII && $0.isNumber })
    }

    // 1) 按空白与显式竖线分隔（保留单值内的空格币种与 ` - 10%` 游离符号，下一步归并）
    var rawTokens: [String] = []
    var cur = ""
    for ch in trimmed {
        if ch.isWhitespace || ch == "|" {
            if !cur.isEmpty {
                rawTokens.append(cur)
                cur = ""
            }
        } else {
            cur.append(ch)
        }
    }
    if !cur.isEmpty { rawTokens.append(cur) }
    // 剔除独立斜杠分隔符（如 `$12.13 / -10%`），保留紧凑日期 `11/28/2026`
    rawTokens = rawTokens.filter { $0 != "/" }
    guard !rawTokens.isEmpty else { return [] }

    // 2) 合并千位空格分组、前导游离符号/币种前缀与后导游离单位/币号/百分号：
    //    - 先判千位空格分组（如 `1` + `245,13` -> `1 245,13`），再判后置币号（`1 245,13 € -10%`、`12.13 € -10%`、`125.13 ₽ -20%`）；
    //    - 连续前导符号/币号（如 `$ - 12.50%`、`- $ 12.50%`、`$12.13 - $ 2.00`）连并到紧邻数值本体，避免拆散空格冲突串。
    var merged: [String] = []
    var i = 0
    while i < rawTokens.count {
        let tok = rawTokens[i]
        if let last = merged.last, canJoinThousandsGroup(prev: last, next: tok) {
            merged[merged.count - 1] = last + " " + tok
            i += 1
            continue
        }
        let isSingleCurrencySym = tok.unicodeScalars.count == 1 && currencySymbols.contains(tok.unicodeScalars.first!)
        let shouldAttachTrailingCurrency: Bool = {
            guard isSingleCurrencySym,
                  let last = merged.last,
                  last.last?.isNumber == true,
                  !hasCurrency(last),
                  !last.hasSuffix("%") else {
                return false
            }
            if i + 1 >= rawTokens.count { return true }
            let next = rawTokens[i + 1]
            let nextFirst = next.first
            return next.contains("%")
                || hasCurrency(next)
                || (nextFirst != nil && "+-−±(".contains(nextFirst!))
        }()
        if shouldAttachTrailingCurrency || (trailingUnitTokens.contains(tok) && merged.last?.last?.isNumber == true) {
            let last = merged[merged.count - 1]
            let joiner = (tok == "%") ? "" : " "
            merged[merged.count - 1] = last + joiner + tok
            i += 1
            continue
        }
        if (leadingSignTokens.contains(tok) || isCurrencyPrefixOnly(tok)), i + 1 < rawTokens.count {
            var combined = tok
            var prevWasCurrency = isCurrencyPrefixOnly(tok)
            var j = i + 1
            while j < rawTokens.count && (leadingSignTokens.contains(rawTokens[j]) || isCurrencyPrefixOnly(rawTokens[j])) {
                let piece = rawTokens[j]
                combined += (prevWasCurrency && !leadingSignTokens.contains(piece) ? " " : "") + piece
                prevWasCurrency = isCurrencyPrefixOnly(piece)
                j += 1
            }
            if j < rawTokens.count {
                let joiner = prevWasCurrency ? " " : ""
                combined += joiner + rawTokens[j]
                merged.append(combined)
                i = j + 1
                continue
            }
        }
        merged.append(tok)
        i += 1
    }

    // 3) 拆分无空格紧连的「币值+折扣/变动」复合串（如 `$12.13-10%`、`12.13€-10%`、`A$84.57-50%`、`€45.00+15%`、`$12.13(-10%)`、`$12.13/-10%`）
    var finalParts: [String] = []
    for tok in merged {
        let chars = Array(tok)
        // 3a) `...(-10%)` 或 `...(+15%)` 形式
        if tok.hasSuffix(")"), let openIdx = chars.firstIndex(of: "("), openIdx >= 2,
           (chars[openIdx - 1].isNumber || (chars[openIdx - 1].unicodeScalars.count == 1 && currencySymbols.contains(chars[openIdx - 1].unicodeScalars.first!))) {
            let left = String(chars[0..<openIdx])
            let right = String(chars[openIdx...])
            if left.contains(where: \.isNumber) && (hasCurrency(left) || left.hasSuffix("%")) && (hasCurrency(right) || right.contains("%")) {
                finalParts.append(left)
                finalParts.append(right)
                continue
            }
        }
        // 3b) `$12.13/-10%` 形式
        if let slashIdx = chars.firstIndex(of: "/"), slashIdx >= 2, slashIdx + 2 < chars.count {
            let left = String(chars[0..<slashIdx])
            let right = String(chars[(slashIdx + 1)...])
            if left.contains(where: \.isNumber) && (hasCurrency(left) || left.hasSuffix("%")) && (hasCurrency(right) || right.hasSuffix("%")) {
                finalParts.append(left)
                finalParts.append(right)
                continue
            }
        }
        // 3c) `$12.13-10%` / `12.13€-10%` / `A$84.57-50%` / `€45.00+15%` 形式：前段含数字且后段以 `+-−±` 起始并构成独立百分比/币值
        var splitAt: Int? = nil
        if chars.count >= 4 {
            for idx in 2..<(chars.count - 1) {
                let ch = chars[idx]
                guard ch == "-" || ch == "+" || ch == "−" || ch == "±" else { continue }
                let prevCh = chars[idx - 1]
                let prevOk = prevCh.isNumber || (prevCh.unicodeScalars.count == 1 && currencySymbols.contains(prevCh.unicodeScalars.first!))
                guard prevOk else { continue }
                let next = chars[idx + 1]
                guard next.isNumber || (next.unicodeScalars.count == 1 && currencySymbols.contains(next.unicodeScalars.first!)) else { continue }
                let left = String(chars[0..<idx])
                let right = String(chars[idx...])
                guard left.contains(where: \.isNumber) else { continue }
                let leftTyped = hasCurrency(left) || left.hasSuffix("%")
                let rightTyped = hasCurrency(right) || right.hasSuffix("%")
                if leftTyped && rightTyped {
                    splitAt = idx
                    break
                }
            }
        }
        if let sIdx = splitAt {
            finalParts.append(String(chars[0..<sIdx]))
            finalParts.append(String(chars[sIdx...]))
        } else {
            finalParts.append(tok)
        }
    }
    return finalParts
}

/// 文本中是否存在「单一数值同时带有货币符号与百分号」的语义冲突（如 `$125.13%`、`₺249.85%`、`$-12.50%`），
/// 属典型 OCR 把 `≤`/`+` 误读成币号的冲突；同格并列的两个独立数值（如促销价+折扣 `$12.13 -10%`、`$12.13-10%`、`A$84.57 -50%`）不属于冲突。
func hasCurrencyPercentConflict(_ text: String) -> Bool {
    let currencySymbols: Set<UnicodeScalar> = Set("$€£¥₹₩₽฿₫₴₺₪₱₦¢".unicodeScalars)
    let parts = splitCompoundNumericParts(text)
    for part in parts {
        var hasCurrency = false
        var hasPercent = false
        for scalar in part.unicodeScalars {
            if currencySymbols.contains(scalar) { hasCurrency = true }
            if scalar == "%" { hasPercent = true }
        }
        if hasCurrency && hasPercent {
            return true
        }
    }
    return false
}

/// 提取前导比较符/正负号（支持单字符 `≤≥±<>+-−≈≠` 与双字符 `<=`/`>=`/`!=`/`~=`）。
private func extractLeadingComparator(_ trimmed: String) -> (prefix: String, rest: String)? {
    for two in ["<=", ">=", "!=", "~="] {
        if trimmed.hasPrefix(two) {
            return (two, String(trimmed.dropFirst(2)).trimmingCharacters(in: .whitespaces))
        }
    }
    guard let first = trimmed.first else { return nil }
    let comparators: Set<Character> = Set("≤≥±<>+-−≈≠")
    guard comparators.contains(first) else { return nil }
    return (String(first), String(trimmed.dropFirst()).trimmingCharacters(in: .whitespaces))
}

/// 判断文本是否为结构完整、无杂字的「比较符/正负号 + 数值/百分比」单元格（如 `≥169.38%`、`≤125.13%`、`+5%`、`>=169.38%`、`+249.85%`、`±197.57%`、`-161.35%`）。
func isWellFormedComparatorNumeric(_ text: String) -> Bool {
    let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
    guard trimmed.count >= 2, let (_, rest) = extractLeadingComparator(trimmed) else { return false }
    let scalars = Array(rest.unicodeScalars)
    guard !scalars.isEmpty, CharacterSet.decimalDigits.contains(scalars[0]) else { return false }
    var digits = 0
    for (idx, scalar) in scalars.enumerated() {
        if CharacterSet.decimalDigits.contains(scalar) {
            digits += 1
        } else if scalar == "." || scalar == "," {
            let prevOk = idx > 0 && CharacterSet.decimalDigits.contains(scalars[idx - 1])
            let nextOk = idx + 1 < scalars.count && CharacterSet.decimalDigits.contains(scalars[idx + 1])
            guard prevOk && nextOk else { return false }
        } else if scalar == "%" {
            guard idx == scalars.count - 1 else { return false }
        } else {
            return false
        }
    }
    return digits >= 1
}

/// 提取结构完整货币单元格的规范币种标记（如 `A$`、`HK$`、`$`、`€`、`¥`、`₩`、`₽`、`元`、`円`、`원`）；不合法时返回 `nil`。
/// 支持前缀币种（`$19.99`/`A$125.13`/`HK$45.00`/`¥1,234`/`₩50,000`）、后缀币种（`125.13 ₽`/`125.13 €`/`125.13元`/`1980円`）与括号负数（`($125.13)`）；
/// 拒绝残缺小数（`A$125.1`/`C$156.3`）、空格断裂数字（`C$268 90`）、数字误读前缀（`8$203.59`）与币号+百分号冲突。
private func extractWellFormedCurrencyMarker(_ text: String) -> String? {
    var body = text.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !body.isEmpty, !hasCurrencyPercentConflict(body) else { return nil }
    if body.contains("*") || body.contains("[") || body.contains("]") { return nil }
    if body.hasPrefix("(") && body.hasSuffix(")") && body.count >= 4 {
        body = String(body.dropFirst().dropLast()).trimmingCharacters(in: .whitespaces)
    }
    if let first = body.first, "+-−".contains(first) {
        body = String(body.dropFirst()).trimmingCharacters(in: .whitespaces)
    }
    guard !body.isEmpty else { return nil }

    let currencySymbols: Set<UnicodeScalar> = Set("$€£¥₹₩₽฿₫₴₺₪₱₦¢".unicodeScalars)
    let cjkCurrencySuffixes: Set<Character> = Set(["元", "块", "円", "원"])

    var marker: String?
    var numPart = ""
    let chars = Array(body)

    // 1) 前缀型：1..=2 大写 ASCII 字母 + `$`（如 `A$`/`C$`/`R$`/`S$`/`HK$`/`US$`/`AU$`）
    if chars.count >= 4,
       chars[0].isASCII && chars[0].isUppercase,
       chars[1] == "$" {
        marker = String(chars[0...1])
        numPart = String(chars.dropFirst(2)).trimmingCharacters(in: .whitespaces)
    } else if chars.count >= 5,
              chars[0].isASCII && chars[0].isUppercase,
              chars[1].isASCII && chars[1].isUppercase,
              chars[2] == "$" {
        marker = String(chars[0...2])
        numPart = String(chars.dropFirst(3)).trimmingCharacters(in: .whitespaces)
    } else if let firstScalar = body.unicodeScalars.first, currencySymbols.contains(firstScalar) {
        // 2) 单符号前缀（如 `$19.99`/`€45.00`/`¥1,234`/`₩50,000`）
        marker = String(firstScalar)
        numPart = String(body.unicodeScalars.dropFirst()).trimmingCharacters(in: .whitespaces)
    } else if let lastChar = chars.last,
              cjkCurrencySuffixes.contains(lastChar)
                || (lastChar.unicodeScalars.count == 1 && currencySymbols.contains(lastChar.unicodeScalars.first!)) {
        // 3) 后缀币种（如 `125.13 ₽`/`125.13 €`/`125.13元`/`1980円`）
        marker = String(lastChar)
        numPart = String(chars.dropLast()).trimmingCharacters(in: .whitespaces)
    }

    guard let foundMarker = marker, !numPart.isEmpty else { return nil }
    // 允许币号紧跟一次负号（如 `$-12.50` / `$−12.50`）
    if let first = numPart.first, "+-−".contains(first) {
        numPart = String(numPart.dropFirst()).trimmingCharacters(in: .whitespaces)
    }
    // 校验数值本体：支持欧陆千位空格分组（`1 245,13 €` / `1 245 €`）与常规 `.`/`,` 小数/千分位；
    // 拒绝残缺小数（`A$125.1`）、破损空格断裂数字（`C$268 90`）；无小数部分则至少 2 位数字（`¥1,234`/`₩50,000`/`1980円`）
    guard isValidSpaceGroupedNumericCore(numPart, hasTypedContext: true, hadLeadingSign: false) else {
        return nil
    }
    let compactNum = String(numPart.unicodeScalars.filter { !CharacterSet.whitespacesAndNewlines.contains($0) })
    let numScalars = Array(compactNum.unicodeScalars)
    guard !numScalars.isEmpty, CharacterSet.decimalDigits.contains(numScalars[0]) else { return nil }
    var digits = 0
    var dotCount = 0
    var commaCount = 0
    for (idx, scalar) in numScalars.enumerated() {
        if CharacterSet.decimalDigits.contains(scalar) {
            digits += 1
        } else if scalar == "." || scalar == "," {
            let prevOk = idx > 0 && CharacterSet.decimalDigits.contains(numScalars[idx - 1])
            let nextOk = idx + 1 < numScalars.count && CharacterSet.decimalDigits.contains(numScalars[idx + 1])
            guard prevOk && nextOk else { return nil }
            if scalar == "." { dotCount += 1 }
            if scalar == "," { commaCount += 1 }
        } else {
            return nil
        }
    }
    if dotCount > 1 && commaCount == 0 {
        // 欧陆多点千分位（如 `1.000.000 €`）
        let segs = compactNum.split(separator: ".")
        guard segs.count >= 3, (1...3).contains(segs[0].count), segs[1...].allSatisfy({ $0.count == 3 }) else {
            return nil
        }
    } else if dotCount == 1 && commaCount == 0 {
        let parts = compactNum.split(separator: ".")
        guard parts.count == 2, parts[1].count == 2 || (parts[0].count <= 3 && parts[1].count == 3), parts[1].allSatisfy(\.isNumber) else {
            return nil
        }
    } else if commaCount == 1 && dotCount == 0 {
        // 兼容美式千分位（`1,234`）与欧陆逗号两位小数（`12,13` / `1 245,13`）
        let parts = compactNum.split(separator: ",")
        let isEuDec = parts.count == 2 && parts[1].count == 2
        let isUsThou = parts.count == 2 && (1...3).contains(parts[0].count) && parts[1].count == 3 && !numPart.contains(where: \.isWhitespace)
        guard isEuDec || isUsThou else { return nil }
    } else if dotCount >= 1 && commaCount >= 1 {
        guard let lastDot = compactNum.lastIndex(of: "."), let lastComma = compactNum.lastIndex(of: ",") else { return nil }
        if lastDot > lastComma {
            guard dotCount == 1 else { return nil }
            let afterDot = compactNum[compactNum.index(after: lastDot)...]
            guard afterDot.count == 2 else { return nil }
        } else {
            guard commaCount == 1 else { return nil }
            let afterComma = compactNum[compactNum.index(after: lastComma)...]
            guard afterComma.count == 2 else { return nil }
        }
    } else {
        guard digits >= 2 else { return nil }
    }
    return foundMarker
}

/// 判断币值/数值是否携带欧陆两位逗号小数（如 `12,13 €`、`1 245,13 €`）或常规小数点小数。
private func hasDecimalFractionMarker(_ text: String) -> Bool {
    if text.contains(".") { return true }
    if let idx = text.lastIndex(of: ",") {
        let after = text[text.index(after: idx)...].prefix(while: { $0.isASCII && $0.isNumber })
        return after.count == 2
    }
    return false
}

/// 判断文本是否为结构完整的纯货币数值单元格（如 `A$125.13`、`HK$45.00`、`¥1,234`、`125.13 ₽`、`($125.13)`）。
func isWellFormedCurrencyNumeric(_ text: String) -> Bool {
    extractWellFormedCurrencyMarker(text) != nil
}

/// `[R5-P1-1]` 微字替换语义守卫：绝不让阶段二 2× 放大结果把阶段一已读对（`conf >= 0.5`）的比较符/正负号/完整币值单元格改成语义冲突或退化结果
///（如 `≥169.38% → 2169.38%` / `≥169.38` / `≥169 38%`、`≤125.13% → $125.13%`、`+249.85% → ₺249.85%`、`A$125.13 → AS125.13` / `$125.13` / `A$125.1`），
/// 同时保留阶段二对残缺/冲突阶段一框的修复能力（如 `$164.34% → ≤164.34%`、`CS216 6* → C$216.62`、`8$203 59 → R$203.59`、`Green coal → Green coat`）。
func shouldPreserveMicroStage1(old: OcrCandidateLine, over cleanLines: [OcrCandidateLine]) -> Bool {
    let oldTrim = old.text.trimmingCharacters(in: .whitespacesAndNewlines)
    let newJoined = cleanLines
        .sorted { $0.x < $1.x }
        .map { $0.text.trimmingCharacters(in: .whitespacesAndNewlines) }
        .joined(separator: " ")
    // 1) 新候选出现「币号 + 百分号」互斥冲突，而旧框没有冲突 -> 拒绝替换
    if !hasCurrencyPercentConflict(oldTrim) && cleanLines.contains(where: { hasCurrencyPercentConflict($0.text) }) {
        return true
    }
    // 2) 旧框已是结构完整的比较符/正负号数值（Vision 对 `≥`/`≤`/`±` 常给 0.5 档置信度），新候选丢失比较符、百分号、小数点或结构破损 -> 拒绝替换
    if old.confidence >= 0.5 && isWellFormedComparatorNumeric(oldTrim) {
        guard isWellFormedComparatorNumeric(newJoined),
              let oldCmp = extractLeadingComparator(oldTrim)?.prefix,
              let newCmp = extractLeadingComparator(newJoined)?.prefix,
              oldCmp == newCmp else {
            return true
        }
        if oldTrim.hasSuffix("%") && !newJoined.hasSuffix("%") {
            return true
        }
        if hasDecimalFractionMarker(oldTrim) && !hasDecimalFractionMarker(newJoined) {
            return true
        }
    }
    // 3) 旧框已是结构完整的币值（如 `A$125.13`/`HK$45.00`/`¥1,234`/`125.13 ₽`/`1 245,13 €`），新候选丢掉币种前缀/币号、丢小数分隔符或结构破损 -> 拒绝替换；
    //    但允许阶段二从裸 `$` 向左补回缺失的 1..=2 字母币种前缀（如 `$125.13 → A$125.13`、`$45.00 → HK$45.00`）
    if old.confidence >= 0.5, let oldMarker = extractWellFormedCurrencyMarker(oldTrim) {
        guard let newMarker = extractWellFormedCurrencyMarker(newJoined),
              newMarker == oldMarker
                || (oldMarker == "$" && newMarker.hasSuffix("$") && newMarker.count > oldMarker.count) else {
            return true
        }
        if hasDecimalFractionMarker(oldTrim) && !hasDecimalFractionMarker(newJoined) {
            return true
        }
    }
    // 4) `[R6-P1-1]` 旧框已是结构完整的复合多值数值（如 `$12.13 -10%`、`A$84.57 -50%`、`12.13 € -10%`），新候选不得截断为单值、丢币种前缀/小数精度或破坏结构
    if old.confidence >= 0.5, isWellFormedCompoundNumeric(oldTrim) {
        let oldParts = splitCompoundNumericParts(oldTrim)
        let newParts = splitCompoundNumericParts(newJoined)
        if !isWellFormedCompoundNumeric(newJoined) || newParts.count < oldParts.count {
            return true
        }
        for idx in 0..<oldParts.count {
            if let oldMarker = extractWellFormedCurrencyMarker(oldParts[idx]) {
                guard let newMarker = extractWellFormedCurrencyMarker(newParts[idx]),
                      newMarker == oldMarker
                        || (oldMarker == "$" && newMarker.hasSuffix("$") && newMarker.count > oldMarker.count) else {
                    return true
                }
            }
            if oldParts[idx].hasSuffix("%") && !newParts[idx].hasSuffix("%") {
                return true
            }
            if hasDecimalFractionMarker(oldParts[idx]) && !hasDecimalFractionMarker(newParts[idx]) {
                return true
            }
        }
    }
    return false
}

/// 单个数值片段的高置信结构化校验（供单值与复合多值共用）。
private func isSingleStrongNumeric(_ trimmed: String) -> Bool {
    guard trimmed.count >= 2 else { return false }

    var body = trimmed
    var hadOuterParens = false
    if body.hasPrefix("(") && body.hasSuffix(")") && body.count >= 4 {
        body = String(body.dropFirst().dropLast()).trimmingCharacters(in: .whitespacesAndNewlines)
        hadOuterParens = true
    }
    guard body.count >= 2 else { return false }

    let currencySymbols: Set<UnicodeScalar> = Set("$€£¥₹₩₽฿₫₴₺₪₱₦¢".unicodeScalars)
    let lowerUnitSuffixes: Set<String> = ["g", "m", "l", "s", "h", "d", "k", "x"]
    let upperUnitSuffixes: Set<String> = ["L", "K", "M", "B", "T", "W", "V", "A", "J", "N", "C", "F", "X"]
    let cjkUnitSuffixes: Set<String> = ["元", "块", "円", "원"]

    var hasCurrencyPrefixLetter = false
    var hasUnitSuffix = false
    var hadLeadingSign = false
    var work = body
    if let cmp = extractLeadingComparator(work) {
        hadLeadingSign = true
        work = cmp.rest
    }

    // 1) 1..=2 大写字母美元/比索前缀（如 `A$125.13`、`C$138.20`、`R$ 125.13`、`S$49.00`、`HK$45.00`、`US$19.99`）
    let workChars = Array(work)
    if workChars.count >= 3,
       workChars[0].isASCII && workChars[0].isUppercase,
       workChars[1] == "$" {
        hasCurrencyPrefixLetter = true
        work = String(workChars.dropFirst()).trimmingCharacters(in: .whitespaces)
    } else if workChars.count >= 4,
              workChars[0].isASCII && workChars[0].isUppercase,
              workChars[1].isASCII && workChars[1].isUppercase,
              workChars[2] == "$" {
        hasCurrencyPrefixLetter = true
        work = String(workChars.dropFirst(2)).trimmingCharacters(in: .whitespaces)
    }

    // 2) 尾部单字母 SI/数量/东亚货币单位（如 `125.13g`、`250 g`、`12.5k`、`37.5°C`、`125.13元`、`1980円`）
    if !hasCurrencyPrefixLetter, let lastChar = work.last,
       lastChar.unicodeScalars.allSatisfy({ CharacterSet.letters.contains($0) }) {
        let lastStr = String(lastChar)
        let isValidUnit = lowerUnitSuffixes.contains(lastStr)
            || upperUnitSuffixes.contains(lastStr)
            || cjkUnitSuffixes.contains(lastStr)
        if isValidUnit {
            var stem = String(work.dropLast()).trimmingCharacters(in: .whitespaces)
            if stem.hasSuffix("°") && (lastStr == "C" || lastStr == "F") {
                stem = String(stem.dropLast()).trimmingCharacters(in: .whitespaces)
            }
            if let prev = stem.last, prev.isNumber {
                hasUnitSuffix = true
                work = stem
            }
        }
    }

    guard letterCounts(work).all == 0 else { return false }

    // `[R7-P1-1]` 区分「合法千位空格分组数值」（`1 245,13 €` / `$1 245.13` / `1 245 678,90 €` / `1 245 g`）与「图表纯整数刻度/游离减号」（`20 40` / `0 50 100` / `100 200` / `10 - 20`），
    // 同时保留币号/单位与数字间的单空格（`R$ 125.13`、`125.13 ₽`、`250 g`）并拒绝空格分隔冲突串（`$ - 12.50%`）。
    let trimmedWork = work.trimmingCharacters(in: .whitespacesAndNewlines)
    var coreForSpaceCheck = trimmedWork
    var coreHasCurrencyOrPct = hasCurrencyPrefixLetter || hasUnitSuffix
    if let firstSc = coreForSpaceCheck.unicodeScalars.first, currencySymbols.contains(firstSc) {
        coreHasCurrencyOrPct = true
        coreForSpaceCheck = String(coreForSpaceCheck.unicodeScalars.dropFirst()).trimmingCharacters(in: .whitespacesAndNewlines)
    } else if let lastSc = coreForSpaceCheck.unicodeScalars.last, currencySymbols.contains(lastSc) {
        coreHasCurrencyOrPct = true
        coreForSpaceCheck = String(coreForSpaceCheck.unicodeScalars.dropLast()).trimmingCharacters(in: .whitespacesAndNewlines)
    }
    if coreForSpaceCheck.hasSuffix("%") {
        coreHasCurrencyOrPct = true
        coreForSpaceCheck = String(coreForSpaceCheck.dropLast()).trimmingCharacters(in: .whitespacesAndNewlines)
    }
    if coreForSpaceCheck.contains(where: \.isWhitespace) {
        guard isValidSpaceGroupedNumericCore(
            coreForSpaceCheck,
            hasTypedContext: coreHasCurrencyOrPct,
            hadLeadingSign: hadLeadingSign
        ) else {
            return false
        }
    }

    let scalars = Array(work.unicodeScalars.filter { !CharacterSet.whitespacesAndNewlines.contains($0) })
    guard !scalars.isEmpty else { return false }
    var digits = 0
    var hasInternalSep = false
    var currencyCount = 0
    var percentCount = 0
    for (idx, scalar) in scalars.enumerated() {
        if CharacterSet.decimalDigits.contains(scalar) {
            digits += 1
        } else if currencySymbols.contains(scalar) {
            currencyCount += 1
            let atBoundary = idx == 0 || idx == scalars.count - 1
            if currencyCount > 1 || !atBoundary { return false }
        } else if scalar == "%" {
            percentCount += 1
            if percentCount > 1 || currencyCount > 0 || idx != scalars.count - 1 || hasUnitSuffix || hasCurrencyPrefixLetter { return false }
        } else if ".,:/".unicodeScalars.contains(scalar) {
            let prevIsDigit = idx > 0 && CharacterSet.decimalDigits.contains(scalars[idx - 1])
            let nextIsDigit = idx + 1 < scalars.count && CharacterSet.decimalDigits.contains(scalars[idx + 1])
            guard prevIsDigit && nextIsDigit else { return false }
            hasInternalSep = true
        } else if "+-−".unicodeScalars.contains(scalar) {
            // [R4-P3-11 / R5-P3-2] 前导正负号至多出现一次（含 `$−12.50` 里的 U+2212，已在顶部剥离的不得在 `$` 后再出现第二次，拦截 `--12.50`/`+-12%`/`-$+12`）
            let validLeading = !hadLeadingSign && idx == 1 && currencySymbols.contains(scalars[0])
            let validInternalHyphen = scalar == "-"
                && idx > 0 && CharacterSet.decimalDigits.contains(scalars[idx - 1])
                && idx + 1 < scalars.count && CharacterSet.decimalDigits.contains(scalars[idx + 1])
            if !validLeading && !validInternalHyphen { return false }
        } else {
            return false
        }
    }
    if hasCurrencyPrefixLetter {
        return currencyCount == 1 && digits >= 2 && digits * 2 >= scalars.count
    }
    if hasUnitSuffix {
        return currencyCount == 0 && percentCount == 0 && digits >= 2 && digits * 2 >= scalars.count
    }
    guard !(currencyCount > 0 && percentCount > 0) else { return false }
    guard scalars.count >= 2 || (hadOuterParens && digits >= 1 && (currencyCount > 0 || percentCount > 0)) else { return false }
    guard digits * 2 >= scalars.count else { return false }
    if (currencyCount > 0 || percentCount > 0) && digits >= 1 { return true }
    if hasInternalSep && digits >= 2 { return true }
    return digits >= 4
}

/// 判断文本是否为由 2..=3 个独立强数值组成的复合单元格（如 `$12.13 -10%`、`$12.13-10%`、`A$84.57 -50%`、`€45.00 +15%`、`$12.13 / $1.00`、`1 245,13 € -10%`），
/// 要求每段各自满足 `isSingleStrongNumeric` 且每段都自带币种/百分号标记（防止 `12.13 30.24 €` 或 `20 40` 等漏币号/并排刻度被误放行）。
func isWellFormedCompoundNumeric(_ text: String) -> Bool {
    let parts = splitCompoundNumericParts(text)
    guard parts.count >= 2 && parts.count <= 3 else { return false }
    let currencySymbols: Set<UnicodeScalar> = Set("$€£¥₹₩₽฿₫₴₺₪₱₦¢".unicodeScalars)
    let cjkCurrencies: Set<Character> = Set(["元", "块", "円", "원"])
    for part in parts {
        guard isSingleStrongNumeric(part) else { return false }
        let partHasMarker = part.contains("%")
            || part.unicodeScalars.contains(where: { currencySymbols.contains($0) })
            || part.contains(where: { cjkCurrencies.contains($0) })
        guard partHasMarker else { return false }
    }
    return true
}

/// 阶段二高置信数值/金额/规格救回判据：
/// 放行单值价格、多币种金额、量纲数值、百分比、日期、4+ 位编号，以及同格并列的「价格 + 折扣/变动」复合数值（如 `$12.13 -10%`、`$12.13-10%`、`A$84.57 -50%`）；
/// 继续严格拦截单值币号+百分号冲突（`$164.34%`、`₺249.85%`）、1–3 位纯整数图表刻度（`0`/`20`/`50`/`100`/`20 40`）与杂点标点串。
func isStrongNumericRescue(_ line: OcrCandidateLine) -> Bool {
    guard line.confidence >= 0.5 else { return false }
    let trimmed = line.text.trimmingCharacters(in: .whitespacesAndNewlines)
    guard trimmed.count >= 2 else { return false }
    if isSingleStrongNumeric(trimmed) {
        return true
    }
    return isWellFormedCompoundNumeric(trimmed)
}

/// `[P2-8]` 按 `x` 升序并在活跃同带中反向查找左邻批次做水平合并（抗同行各列 1–2px 纵坐标抖动），
/// 防止宽表格（纵向合批后仍超 24 块）被 24 片上限截断右侧/底部列。
func mergeHorizontalBandClusters(_ clusters: [PixelRect], maxGapX: Int = 140, maxWidth: Int = 1400) -> [PixelRect] {
    guard clusters.count >= 2 else { return clusters }
    let byX = clusters.sorted { a, b in
        if a.x != b.x { return a.x < b.x }
        return a.y < b.y
    }
    var merged: [PixelRect] = []
    for c in byX {
        var didMerge = false
        for i in merged.indices.reversed() {
            let b = merged[i]
            if abs(c.y - b.y) <= 28,
               abs(c.bottom - b.bottom) <= 28,
               c.x - b.right >= -16,
               c.x - b.right <= maxGapX,
               max(b.right, c.right) - min(b.x, c.x) <= maxWidth {
                let nx = min(b.x, c.x)
                let ny = min(b.y, c.y)
                let nr = max(b.right, c.right)
                let nb = max(b.bottom, c.bottom)
                merged[i] = PixelRect(x: nx, y: ny, w: nr - nx, h: nb - ny)
                didMerge = true
                break
            }
        }
        if !didMerge {
            merged.append(c)
        }
    }
    return merged.sorted { a, b in
        if a.y != b.y { return a.y < b.y }
        return a.x < b.x
    }
}

/// `[P2-7 / R4-P1-1]` 协调阶段一可疑窄高框、宽图低清微字框与阶段二补救结果：
/// - 纯标点无字无数字窄高框直接移除；
/// - 可疑窄高框内救回 `>=2` 条横排格时移除旧窄高框并保留全部横排格，其余重叠按更可信者择一；
/// - 宽图（`maxRegionCropW >= 2200`）1× 阶段一极小字框（`isUnderResolvedWideMicroBox`）若被阶段二 2× 高清切片命中，
///   由高清结果替换旧低清框（修好 `Green coal`→`Green coat`、`dres`→`Purple dress`、`CS216 6*`→`C$216.62`），未命中则原样保留，严禁叠框或丢行。
func reconcileSuspiciousTallBoxes(
    chosen: [OcrCandidateLine],
    rescued: [OcrCandidateLine],
    raster: Raster? = nil,
    maxRegionCropW: Int = 0
) -> (chosen: [OcrCandidateLine], keptRescued: [OcrCandidateLine]) {
    guard !rescued.isEmpty else { return (chosen, rescued) }
    var indicesToRemove = Set<Int>()
    var rescuedDropIndices = Set<Int>()
    var rescuedProtected = Set<Int>()
    for (ci, line) in chosen.enumerated() {
        let isTall = isSuspiciousTallColumnBox(line)
        let isMicro = !isTall && raster.map { isUnderResolvedWideMicroBox(line, in: $0, maxRegionCropW: maxRegionCropW) } == true
        guard isTall || isMicro else { continue }

        if isMicro {
            // [R4-P1-7] 强纵对齐 + 水平覆盖守卫：防止紧邻行 3.5px 擦边、局部碎片（`$12,450` 盖掉整行）或低置信 0.3 噪点删掉合法阶段一行
            let overlappingIdx = rescued.indices.filter { ri in
                let r = rescued[ri]
                let vOv = min(line.y + line.h, r.y + r.h) - max(line.y, r.y)
                let hOv = min(line.x + line.w, r.x + r.w) - max(line.x, r.x)
                let minH = max(1.0, min(line.h, r.h))
                let maxH = max(1.0, max(line.h, r.h))
                let minW = max(1.0, min(line.w, r.w))
                let midDiff = abs((line.y + line.h * 0.5) - (r.y + r.h * 0.5))
                return vOv >= minH * 0.45 && midDiff <= maxH * 0.45 && hOv >= minW * 0.35
            }
            if !overlappingIdx.isEmpty {
                let cleanIdx = overlappingIdx.filter { ri in
                    let r = rescued[ri]
                    return !isSuspiciousTallColumnBox(r) && r.confidence >= 0.5
                }
                let badIdx = overlappingIdx.filter { !cleanIdx.contains($0) }
                // 计算 cleanIdx 对 line 的水平覆盖并集（按区间合并计算真实覆盖宽度）
                var coveredSpans: [(Double, Double)] = cleanIdx.compactMap { ri in
                    let r = rescued[ri]
                    let s = max(line.x, r.x)
                    let e = min(line.x + line.w, r.x + r.w)
                    return e > s ? (s, e) : nil
                }
                coveredSpans.sort { $0.0 < $1.0 }
                var unionHOv = 0.0
                var curS = 0.0
                var curE = -1.0
                for (s, e) in coveredSpans {
                    if curE < 0 {
                        curS = s; curE = e
                    } else if s <= curE {
                        curE = max(curE, e)
                    } else {
                        unionHOv += (curE - curS)
                        curS = s; curE = e
                    }
                }
                if curE >= curS { unionHOv += (curE - curS) }
                let expandsTruncated = cleanIdx.contains { ri in
                    let r = rescued[ri]
                    let hOv = min(line.x + line.w, r.x + r.w) - max(line.x, r.x)
                    return hOv >= line.w * 0.55 && r.w >= line.w * 1.1 && r.text.count >= line.text.count + 2
                }
                let cleanLines = cleanIdx.map { rescued[$0] }
                let preserveOld = !cleanLines.isEmpty && shouldPreserveMicroStage1(old: line, over: cleanLines)
                if !cleanIdx.isEmpty && !preserveOld && (unionHOv >= line.w * 0.70 || expandsTruncated) {
                    indicesToRemove.insert(ci)
                    for ri in cleanIdx { rescuedProtected.insert(ri) }
                    for ri in badIdx { rescuedDropIndices.insert(ri) }
                } else {
                    for ri in overlappingIdx {
                        let r = rescued[ri]
                        let hOv = min(line.x + line.w, r.x + r.w) - max(line.x, r.x)
                        if !cleanIdx.contains(ri) || hOv >= max(1.0, r.w) * 0.50 {
                            rescuedDropIndices.insert(ri)
                        }
                    }
                }
            }
            continue
        }

        let trimmed = line.text.trimmingCharacters(in: .whitespacesAndNewlines)
        if letterCounts(trimmed).all == 0 && !trimmed.contains(where: \.isNumber) {
            indicesToRemove.insert(ci)
            continue
        }
        let overlappingIdx = rescued.indices.filter { ri in
            linesOverlap(line, rescued[ri], threshold: 0.35)
        }
        let horizontalHits = overlappingIdx.filter { ri in
            let r = rescued[ri]
            return r.w >= r.h * 0.8
        }
        if horizontalHits.count >= 2 {
            indicesToRemove.insert(ci)
            for ri in overlappingIdx { rescuedProtected.insert(ri) }
        } else if !overlappingIdx.isEmpty {
            let bestIdx = overlappingIdx.max { a, b in
                let la = rescued[a], lb = rescued[b]
                if la.confidence != lb.confidence { return la.confidence < lb.confidence }
                return la.text.count < lb.text.count
            }!
            let best = rescued[bestIdx]
            let bestIsCleaner = best.confidence > line.confidence + 0.1
                || (best.w >= best.h * 0.8 && !isSuspiciousTallColumnBox(best) && best.confidence >= 0.5)
            if bestIsCleaner {
                indicesToRemove.insert(ci)
                rescuedProtected.insert(bestIdx)
                for ri in overlappingIdx where ri != bestIdx {
                    rescuedDropIndices.insert(ri)
                }
            } else {
                for ri in overlappingIdx {
                    rescuedDropIndices.insert(ri)
                }
            }
        }
    }
    let finalDrop = rescuedDropIndices.subtracting(rescuedProtected)
    let nextChosen = indicesToRemove.isEmpty
        ? chosen
        : chosen.enumerated().compactMap { indicesToRemove.contains($0.offset) ? nil : $0.element }
    let keptRescued = finalDrop.isEmpty
        ? rescued
        : rescued.enumerated().compactMap { finalDrop.contains($0.offset) ? nil : $0.element }
    return (nextChosen, keptRescued)
}

/// 提取同页已确认的 1..=2 大写字母美元/比索前缀（支持前导正负号或括号，如 `A$125.13`、`HK$45.00`、`-C$12.00`、`(A$99.00)`）。
func extractConfirmedDollarPrefix(_ text: String) -> String? {
    var body = text.trimmingCharacters(in: .whitespacesAndNewlines)
    if body.hasPrefix("(") && body.hasSuffix(")") && body.count >= 5 {
        body = String(body.dropFirst().dropLast()).trimmingCharacters(in: .whitespaces)
    }
    if let first = body.first, "+-−".contains(first) {
        body = String(body.dropFirst()).trimmingCharacters(in: .whitespaces)
    }
    let chars = Array(body)
    if chars.count >= 4,
       chars[0].isASCII && chars[0].isUppercase,
       chars[1] == "$",
       chars.dropFirst(2).contains(where: \.isNumber) {
        return String(chars[0])
    }
    if chars.count >= 5,
       chars[0].isASCII && chars[0].isUppercase,
       chars[1].isASCII && chars[1].isUppercase,
       chars[2] == "$",
       chars.dropFirst(3).contains(where: \.isNumber) {
        return String(chars[0...1])
    }
    return nil
}

/// 解析小字号单元格里疑似把 `$` 误读成 `S`/`5`/`[` 的币值文本（如 `AS156.31`、`A5156.31`、`-AS1,234.56`、`HK5125`），
/// 严格仅从「前缀 + 误读符」之后的数值尾部提取 `tailDigits`（避免把误读的 `'5'` 混入原数字串），并保留负号/括号形态供复读校验对齐。
func parseAmbiguousDollarCell(_ text: String, confirmedPrefixes: Set<String>) -> (prefix: String, tailDigits: String, hasMinus: Bool, hasParens: Bool)? {
    var body = text.trimmingCharacters(in: .whitespacesAndNewlines)
    var hasParens = false
    if body.hasPrefix("(") && body.hasSuffix(")") && body.count >= 5 {
        body = String(body.dropFirst().dropLast()).trimmingCharacters(in: .whitespaces)
        hasParens = true
    }
    var hasMinus = false
    if let first = body.first, "+-−".contains(first) {
        hasMinus = (first == "-" || first == "−")
        body = String(body.dropFirst()).trimmingCharacters(in: .whitespaces)
    }
    let chars = Array(body)
    // 按 2 字母前缀优先、再 1 字母前缀匹配
    for pLen in [2, 1] {
        guard chars.count >= pLen + 3 else { continue }
        let pref = String(chars[0..<pLen])
        guard confirmedPrefixes.contains(pref) else { continue }
        let sym = chars[pLen]
        guard sym == "S" || sym == "5" || sym == "[" else { continue }
        let tail = String(chars.dropFirst(pLen + 1)).trimmingCharacters(in: .whitespaces)
        let tailScalars = Array(tail.unicodeScalars)
        guard !tailScalars.isEmpty, CharacterSet.decimalDigits.contains(tailScalars[0]) else { continue }
        var digits = ""
        var dotCount = 0
        var valid = true
        for (idx, scalar) in tailScalars.enumerated() {
            if CharacterSet.decimalDigits.contains(scalar) {
                digits.unicodeScalars.append(scalar)
            } else if scalar == "." || scalar == "," {
                let prevOk = idx > 0 && CharacterSet.decimalDigits.contains(tailScalars[idx - 1])
                let nextOk = idx + 1 < tailScalars.count && CharacterSet.decimalDigits.contains(tailScalars[idx + 1])
                if !prevOk || !nextOk { valid = false; break }
                if scalar == "." { dotCount += 1 }
            } else {
                valid = false
                break
            }
        }
        guard valid, dotCount <= 1, digits.count >= 2 else { continue }
        if dotCount == 1 {
            let parts = tail.split(separator: ".")
            guard parts.count == 2, parts[1].count == 2, parts[1].allSatisfy(\.isNumber) else { continue }
        }
        return (pref, digits, hasMinus, hasParens)
    }
    return nil
}

/// 校验 2× Vision 复读候选是否真正读出了 `<prefix>$` 且 `$` 后的数字序列与原单元格数值尾部完全一致（同时校验负号/括号形态一致，防把 `A5156.31` 错配成 `A$5156.31` 或把 `-AS156.31` 丢负号改成 `A$156.31`）。
func matchesRecoveredCurrencyCandidate(
    _ candText: String,
    wantPrefix: String,
    origTailDigits: String,
    origHasMinus: Bool = false,
    origHasParens: Bool = false
) -> Bool {
    let ct = candText.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !hasCurrencyPercentConflict(ct) else { return false }
    var body = ct
    var candParens = false
    if body.hasPrefix("(") && body.hasSuffix(")") && body.count >= 5 {
        body = String(body.dropFirst().dropLast()).trimmingCharacters(in: .whitespaces)
        candParens = true
    }
    var candMinus = false
    if let first = body.first, "+-−".contains(first) {
        candMinus = (first == "-" || first == "−")
        body = String(body.dropFirst()).trimmingCharacters(in: .whitespaces)
    }
    guard candMinus == origHasMinus && candParens == origHasParens else { return false }
    let wantHead = "\(wantPrefix)$"
    guard body.hasPrefix(wantHead) else { return false }
    let tail = String(body.dropFirst(wantHead.count))
    let tailDigits = tail.filter(\.isNumber)
    return !tailDigits.isEmpty && tailDigits == origTailDigits
}

/// `[R5-P2-AUD / R6-P2-LOAD]` 对同页已出现 `<X>$<digits>` 币种前缀（如 `A$`/`C$`/`R$`/`S$`/`HK$`/`US$`）、但个别极小字号单元格在 1× Vision 下将 `$` 误读为 `S`/`5`/`[`
///（如 `AS156.31`、`A5156.31`、`CS216.62`、`-AS1,234.56`）的情形，先将邻近待复检单元格按紧致区域合批做 `2×` 放大并行 Vision 复读（如 650×390 澳元裁图 34 格一次调用完成、约 0.2s，消除高并发负载下逐格调用超时），
/// 仅对批内仍未确认的极少数残余单元格做 `±10px` 逐格 `2×` 兜底复读；若真实像素确为字母 `S`（如 SKU 编号），2× Vision 仍读出 `AS...` 而保持原样；仅当 2× 真实读出 `<X>$` 且尾部数字与符号一致时替换。
/// 常规页面无此类配对时 O(N) 预检零开销直接返回，绝不改变已有夹具输出。
private func recheckAmbiguousSmallCurrencyCells(
    cg: CGImage,
    chosen: [OcrCandidateLine],
    startedAt: Date
) -> [OcrCandidateLine] {
    guard Date().timeIntervalSince(startedAt) < 18.0 else { return chosen }
    var confirmedPrefixes = Set<String>()
    for line in chosen {
        if let pref = extractConfirmedDollarPrefix(line.text) {
            confirmedPrefixes.insert(pref)
        }
    }
    guard !confirmedPrefixes.isEmpty else { return chosen }

    struct Target {
        let idx: Int
        let prefix: String
        let tailDigits: String
        let hasMinus: Bool
        let hasParens: Bool
        let padRect: PixelRect
    }

    let pad = 10
    let targets: [Target] = chosen.enumerated().compactMap { idx, line in
        guard line.w <= 140.0, line.h <= 34.0,
              let parsed = parseAmbiguousDollarCell(line.text, confirmedPrefixes: confirmedPrefixes) else {
            return nil
        }
        let cx0 = max(0, clampPixel(line.x.rounded(.down)) - pad)
        let cy0 = max(0, clampPixel(line.y.rounded(.down)) - pad)
        let cx1 = min(cg.width, clampPixel((line.x + line.w).rounded(.up)) + pad)
        let cy1 = min(cg.height, clampPixel((line.y + line.h).rounded(.up)) + pad)
        let rect = PixelRect(x: cx0, y: cy0, w: cx1 - cx0, h: cy1 - cy0)
        guard rect.w >= 12, rect.h >= 8 else { return nil }
        return Target(
            idx: idx,
            prefix: parsed.prefix,
            tailDigits: parsed.tailDigits,
            hasMinus: parsed.hasMinus,
            hasParens: parsed.hasParens,
            padRect: rect
        )
    }
    guard !targets.isEmpty else { return chosen }

    let capped = Array(targets.prefix(64))
    let fullW = Double(cg.width)
    let fullH = Double(cg.height)
    let recheckStarted = Date()
    let lock = NSLock()
    var replacements: [Int: OcrCandidateLine] = [:]
    var matchedTargetPositions = Set<Int>()

    // 1) 优先按紧致区域合批（w <= 1200 && h <= 640），将整表 20–64 格压缩成 1–3 次 2× Vision 调用，避免高并行负载下 34 次独立 ANE 调用耗尽预算
    let rects = capped.map(\.padRect)
    var batches = batchUncoveredClusters(rects, maxGapY: 64, maxBatchH: 480)
    if batches.count > 1 {
        batches = mergeHorizontalBandClusters(batches, maxGapX: 180, maxWidth: 1200)
    }
    let compactBatches = batches.filter { $0.w <= 1200 && $0.h <= 640 }

    let queue = OperationQueue()
    queue.maxConcurrentOperationCount = 4
    queue.qualityOfService = .userInitiated

    if !compactBatches.isEmpty && compactBatches.count < capped.count {
        for batchRect in compactBatches {
            let memberPos = capped.indices.filter { pos in
                let r = capped[pos].padRect
                let cx = r.x + r.w / 2
                let cy = r.y + r.h / 2
                return cx >= batchRect.x && cx <= batchRect.right && cy >= batchRect.y && cy <= batchRect.bottom
            }
            guard !memberPos.isEmpty else { continue }
            queue.addOperation {
                guard Date().timeIntervalSince(startedAt) < 19.0,
                      Date().timeIntervalSince(recheckStarted) < 6.0 else { return }
                guard let subCG = materializeCrop(cg, rect: batchRect, scale: 2, hasTransparency: false) else { return }
                let req = makeTextRequest(languages: ["en-US"], automatic: false)
                let handler = VNImageRequestHandler(cgImage: subCG, options: [:])
                guard (try? handler.perform([req])) != nil else { return }
                let cands = extractCandidateLines(from: req, crop: batchRect, fullWidth: fullW, fullHeight: fullH, minConfidence: 0.5)
                var localHits: [(pos: Int, idx: Int, line: OcrCandidateLine)] = []
                for pos in memberPos {
                    let target = capped[pos]
                    let orig = chosen[target.idx]
                    if let best = cands.first(where: { cand in
                        matchesRecoveredCurrencyCandidate(
                            cand.text,
                            wantPrefix: target.prefix,
                            origTailDigits: target.tailDigits,
                            origHasMinus: target.hasMinus,
                            origHasParens: target.hasParens
                        ) && linesOverlap(orig, cand, threshold: 0.35)
                    }) {
                        localHits.append((pos, target.idx, best))
                    }
                }
                if !localHits.isEmpty {
                    lock.lock()
                    for hit in localHits {
                        replacements[hit.idx] = hit.line
                        matchedTargetPositions.insert(hit.pos)
                    }
                    lock.unlock()
                }
            }
        }
        queue.waitUntilAllOperationsAreFinished()
    }

    // 2) 仅对合批后仍未恢复的残余格做逐格紧裁剪 2× 兜底（同时兼容批内未能覆盖或零散孤立格）
    let remaining = capped.indices.filter { !matchedTargetPositions.contains($0) }
    if !remaining.isEmpty && Date().timeIntervalSince(startedAt) < 19.0 && Date().timeIntervalSince(recheckStarted) < 6.0 {
        for pos in remaining {
            let target = capped[pos]
            queue.addOperation {
                guard Date().timeIntervalSince(startedAt) < 19.0,
                      Date().timeIntervalSince(recheckStarted) < 6.0 else { return }
                let orig = chosen[target.idx]
                guard let subCG = materializeCrop(cg, rect: target.padRect, scale: 2, hasTransparency: false) else { return }
                let req = makeTextRequest(languages: ["en-US"], automatic: false)
                let handler = VNImageRequestHandler(cgImage: subCG, options: [:])
                guard (try? handler.perform([req])) != nil else { return }
                let cands = extractCandidateLines(from: req, crop: target.padRect, fullWidth: fullW, fullHeight: fullH, minConfidence: 0.5)
                if let best = cands.first(where: { cand in
                    matchesRecoveredCurrencyCandidate(
                        cand.text,
                        wantPrefix: target.prefix,
                        origTailDigits: target.tailDigits,
                        origHasMinus: target.hasMinus,
                        origHasParens: target.hasParens
                    ) && linesOverlap(orig, cand, threshold: 0.35)
                }) {
                    lock.lock()
                    replacements[target.idx] = best
                    lock.unlock()
                }
            }
        }
        queue.waitUntilAllOperationsAreFinished()
    }

    guard !replacements.isEmpty else { return chosen }
    var updated = chosen
    for (idx, line) in replacements {
        updated[idx] = line
    }
    return updated
}

/// `[R6-P2-ROW]` 对阶段一+二后仍残留单值「币号 + 百分号」冲突的小单元格（如 `$164.34%` / `$177.41%` / `$190.48%`，常系 `≤` 被误读为 `$`），
/// 单独紧裁 `±10px` 放大 2× 交由 Vision（`en-US`, `automatic: false`）复读；仅当 2× 读出无冲突的结构化比较符/数值且数字序列完全一致时替换。
/// 常规页面无冲突单元格时 O(N) 预检零开销直接返回。
private func recheckCurrencyPercentConflictCells(
    cg: CGImage,
    chosen: [OcrCandidateLine],
    startedAt: Date
) -> [OcrCandidateLine] {
    guard Date().timeIntervalSince(startedAt) < 18.0 else { return chosen }
    let targets: [(idx: Int, origDigits: String)] = chosen.enumerated().compactMap { idx, line in
        guard line.w <= 160.0, line.h <= 36.0, hasCurrencyPercentConflict(line.text) else { return nil }
        let digits = line.text.filter(\.isNumber)
        guard digits.count >= 2 else { return nil }
        return (idx, digits)
    }
    guard !targets.isEmpty else { return chosen }

    let capped = Array(targets.prefix(24))
    let fullW = Double(cg.width)
    let fullH = Double(cg.height)
    let pad = 10
    let recheckStarted = Date()
    let lock = NSLock()
    var replacements: [Int: OcrCandidateLine] = [:]
    let queue = OperationQueue()
    queue.maxConcurrentOperationCount = 4
    queue.qualityOfService = .userInitiated

    for target in capped {
        queue.addOperation {
            guard Date().timeIntervalSince(startedAt) < 19.0,
                  Date().timeIntervalSince(recheckStarted) < 3.0 else { return }
            let orig = chosen[target.idx]
            let cx0 = max(0, clampPixel(orig.x.rounded(.down)) - pad)
            let cy0 = max(0, clampPixel(orig.y.rounded(.down)) - pad)
            let cx1 = min(cg.width, clampPixel((orig.x + orig.w).rounded(.up)) + pad)
            let cy1 = min(cg.height, clampPixel((orig.y + orig.h).rounded(.up)) + pad)
            let cropRect = PixelRect(x: cx0, y: cy0, w: cx1 - cx0, h: cy1 - cy0)
            guard cropRect.w >= 12, cropRect.h >= 8,
                  let subCG = materializeCrop(cg, rect: cropRect, scale: 2, hasTransparency: false) else { return }
            let req = makeTextRequest(languages: ["en-US"], automatic: false)
            let handler = VNImageRequestHandler(cgImage: subCG, options: [:])
            guard (try? handler.perform([req])) != nil else { return }
            let cands = extractCandidateLines(from: req, crop: cropRect, fullWidth: fullW, fullHeight: fullH, minConfidence: 0.5)
            // 仅接受保留百分号且无币号冲突的清晰结果（严禁把 `$164.34%` 退化为美元价 `$164.34` 或裸数字 `164.34`），优先取带比较符的百分比
            let validCands = cands.filter { cand in
                let ct = cand.text.trimmingCharacters(in: .whitespacesAndNewlines)
                guard !hasCurrencyPercentConflict(ct),
                      ct.hasSuffix("%"),
                      extractWellFormedCurrencyMarker(ct) == nil,
                      isWellFormedComparatorNumeric(ct) || isSingleStrongNumeric(ct),
                      linesOverlap(orig, cand, threshold: 0.35) else {
                    return false
                }
                return ct.filter(\.isNumber) == target.origDigits
            }
            if let best = validCands.first(where: { isWellFormedComparatorNumeric($0.text.trimmingCharacters(in: .whitespacesAndNewlines)) })
                ?? validCands.first {
                lock.lock()
                replacements[target.idx] = best
                lock.unlock()
            }
        }
    }
    queue.waitUntilAllOperationsAreFinished()
    guard !replacements.isEmpty else { return chosen }
    var updated = chosen
    for (idx, line) in replacements {
        updated[idx] = line
    }
    return updated
}

/// `[R6-P2-PM / R7-P2-PM]` 像素级几何判定数值框首字形是否为无衬线 `±`，返回 `(isPM, glyphRightX, inkThresh, bg, gy0, gy1)`：
/// 1) 支持常规有空白隔离行的 `±`（如 14px/13px Bold `7×11`/`7×7`）以及小字号 Regular 零间隙紧密 `±`（如 14px/13px Regular `6×8`，严格要求顶/底竖笔对称且十字横杠与底横杠左右边缘齐宽，杜绝 `士`/`土`/`‡`/`†`/`+`/`t`/`₺`/`=` 误判）；
/// 2) 当紧随数字（如 `2`）在最底基线行与 `±` 粘连时，改按上部行寻找首个列空隙精确剥离前导字形。
private func inspectLeadingPlusMinusGlyph(
    _ line: OcrCandidateLine,
    in raster: Raster
) -> (isPM: Bool, gx0: Int, gx1: Int, gy0: Int, gy1: Int, inkThresh: Int, bg: (Int, Int, Int)) {
    let fail = (false, 0, 0, 0, 0, 0, (0, 0, 0))
    let x0 = max(0, clampPixel(line.x.rounded(.down)))
    let y0 = max(0, clampPixel(line.y.rounded(.down)))
    let x1 = min(raster.width, clampPixel((line.x + line.w).rounded(.up)))
    let y1 = min(raster.height, clampPixel((line.y + line.h).rounded(.up)))
    guard x1 - x0 >= 14, y1 - y0 >= 7 else { return fail }

    // 从框四周边线取中位背景色（同时适配浅底黑字与深底白字）
    var rs: [Int] = []
    var gs: [Int] = []
    var bs: [Int] = []
    rs.reserveCapacity((x1 - x0) * 2 + (y1 - y0) * 2)
    gs.reserveCapacity((x1 - x0) * 2 + (y1 - y0) * 2)
    bs.reserveCapacity((x1 - x0) * 2 + (y1 - y0) * 2)
    for x in x0..<x1 {
        let top = raster.rgb(x, y0)
        let bot = raster.rgb(x, y1 - 1)
        rs.append(top.0); gs.append(top.1); bs.append(top.2)
        rs.append(bot.0); gs.append(bot.1); bs.append(bot.2)
    }
    for y in y0..<y1 {
        let l = raster.rgb(x0, y)
        let r = raster.rgb(x1 - 1, y)
        rs.append(l.0); gs.append(l.1); bs.append(l.2)
        rs.append(r.0); gs.append(r.1); bs.append(r.2)
    }
    rs.sort(); gs.sort(); bs.sort()
    let mid = rs.count / 2
    let bg = (rs[mid], gs[mid], bs[mid])

    var maxDist = 0
    for y in y0..<y1 {
        for x in x0..<x1 {
            let d = colorDistance(raster.rgb(x, y), bg)
            if d > maxDist { maxDist = d }
        }
    }
    guard maxDist >= 120 else { return fail }
    let inkThresh = max(90, maxDist * 55 / 100)

    func scanLeadingSpan(yLo: Int, yHi: Int, maxX: Int) -> (Int, Int) {
        var gx0 = -1
        var gx1 = -1
        for x in x0..<maxX {
            var colInk = false
            for y in yLo..<yHi {
                if colorDistance(raster.rgb(x, y), bg) >= inkThresh {
                    colInk = true
                    break
                }
            }
            if colInk {
                if gx0 < 0 { gx0 = x }
                gx1 = x + 1
            } else if gx0 >= 0 {
                break
            }
        }
        return (gx0, gx1)
    }

    func verticalBounds(gx0: Int, gx1: Int) -> (Int, Int) {
        var gy0 = y1
        var gy1 = y0
        for y in y0..<y1 {
            for x in gx0..<gx1 {
                if colorDistance(raster.rgb(x, y), bg) >= inkThresh {
                    if y < gy0 { gy0 = y }
                    if y + 1 > gy1 { gy1 = y + 1 }
                }
            }
        }
        return (gy0, gy1)
    }

    let scanRight = min(x1, x0 + max(18, (y1 - y0) * 2))
    var (gx0, gx1) = scanLeadingSpan(yLo: y0, yHi: y1, maxX: scanRight)
    guard gx0 >= 0, gx1 - gx0 >= 5 else { return fail }
    var (gy0, gy1) = verticalBounds(gx0: gx0, gx1: gx1)
    var gw = gx1 - gx0
    var gh = gy1 - gy0

    // 若首字形在基线或中下部与后续数字（如 `2` 基线或 `4` 中下横杠）粘连导致过宽，逐级改按上部行切分首个独立字形列再回算全高
    if gh >= 7 && Double(gw) > Double(gh) * 1.15 {
        for upperHi in [max(gy0 + 5, gy1 - 2), gy0 + max(4, (gh * 60) / 100)] {
            if Double(gw) <= Double(gh) * 1.15 { break }
            if upperHi > gy0 && upperHi < gy1 {
                let (ugx0, ugx1) = scanLeadingSpan(yLo: gy0, yHi: upperHi, maxX: min(x1, gx0 + max(14, gh * 2)))
                if ugx0 >= 0 && ugx1 - ugx0 >= 5 && ugx1 < gx1 {
                    gx0 = ugx0
                    gx1 = ugx1
                    (gy0, gy1) = verticalBounds(gx0: gx0, gx1: gx1)
                    gw = gx1 - gx0
                    gh = gy1 - gy0
                }
            }
        }
    }
    guard gh >= 7, Double(gw) <= Double(gh) * 1.35, Double(gw) >= Double(gh) * 0.40 else { return fail }

    struct RowInfo {
        let count: Int
        let span: Int
        let left: Int
        let right: Int
        let runs: Int
    }
    var rows: [RowInfo] = []
    rows.reserveCapacity(gh)
    for y in gy0..<gy1 {
        var cnt = 0
        var l = gx1
        var rr = gx0 - 1
        var runs = 0
        var inRun = false
        for x in gx0..<gx1 {
            let ink = colorDistance(raster.rgb(x, y), bg) >= inkThresh
            if ink {
                cnt += 1
                if x < l { l = x }
                if x > rr { rr = x }
                if !inRun { runs += 1; inRun = true }
            } else {
                inRun = false
            }
        }
        rows.append(RowInfo(count: cnt, span: cnt > 0 ? (rr - l + 1) : 0, left: l, right: rr, runs: runs))
    }

    // 1) 底部须为连续完整横杠，且位于字形最底行（下方绝无竖笔穿出，彻底排除 `‡`/`†`）
    let minBarSpan = max(5, (gw * 78 + 99) / 100)
    let botBarEnd = gh - 1
    var botBarStart = botBarEnd
    while botBarStart >= 0
        && rows[botBarStart].span >= minBarSpan
        && rows[botBarStart].runs == 1
        && rows[botBarStart].count * 100 >= rows[botBarStart].span * 72 {
        botBarStart -= 1
    }
    botBarStart += 1
    let botBarH = botBarEnd - botBarStart + 1
    guard botBarH >= 1, botBarH <= max(4, gh * 35 / 100), botBarStart >= gh / 2 else { return fail }

    // 1b) `[R8-P1-2]` 严禁将带下划线/超链接或表格底边线的正号 `+`（如蓝色带下划线 `+12.5%`、`+5%`，gap=0/1/2px）误判为 `±`：
    //     真 `±` 底横杠在紧排粗体下至多在 `gx1` 处与紧邻数字 `'2'` 基线局部粘连（仅占整行后段 13%–27%），绝不会向左伸出 `gx0`、
    //     绝不会连续贯通整行后段 `>= 75%`、也绝不会在远离 `gx1` 的多个字符间空白列上出现连续填墨（覆盖实线、skip-ink 与虚线下划线）。
    let botAbsStart = gy0 + botBarStart
    let botAbsEnd = gy0 + botBarEnd
    for y in botAbsStart...botAbsEnd {
        var leftExt = 0
        while gx0 - 1 - leftExt >= x0 && colorDistance(raster.rgb(gx0 - 1 - leftExt, y), bg) >= inkThresh {
            leftExt += 1
        }
        if leftExt >= max(4, gw / 2) {
            return fail
        }
    }
    if x1 - gx1 >= max(6, gw) {
        var lastLineInkX = gx1
        for x in stride(from: x1 - 1, through: gx1, by: -1) {
            var colHasInk = false
            for y in y0..<y1 {
                if colorDistance(raster.rgb(x, y), bg) >= inkThresh {
                    colHasInk = true
                    break
                }
            }
            if colHasInk {
                lastLineInkX = x + 1
                break
            }
        }
        let spanAfter = lastLineInkX - gx1
        if spanAfter >= max(6, gw) {
            // 找出后续区域 `[gx1..<lastLineInkX]` 中远离 `gx1`（`idx >= 2`，排除 `±` 与首数字 `2` 紧排 1-2px 粘连）且上方字形主干无墨的字间空隙列
            var isFarInterCharGap = [Bool](repeating: false, count: spanAfter)
            var farGapCols = 0
            var gapRegions = 0
            if spanAfter > 2 {
                for idx in 2..<spanAfter {
                    let x = gx1 + idx
                    var upperInk = false
                    for y in gy0..<botAbsStart {
                        if colorDistance(raster.rgb(x, y), bg) >= inkThresh {
                            upperInk = true
                            break
                        }
                    }
                    if !upperInk {
                        isFarInterCharGap[idx] = true
                        farGapCols += 1
                        if idx == 2 || !isFarInterCharGap[idx - 1] {
                            gapRegions += 1
                        }
                    }
                }
            }
            let minDashRun = max(4, gw / 2)
            for y in botAbsStart...botAbsEnd {
                var rightExt = 0
                while gx1 + rightExt < lastLineInkX && colorDistance(raster.rgb(gx1 + rightExt, y), bg) >= inkThresh {
                    rightExt += 1
                }
                // a) 底横杠沿该行连续贯通整行剩余字符 `>= 75%`（实线下划线/超链接/表格边线）
                if rightExt * 100 >= spanAfter * 75 {
                    return fail
                }
                // 按水平连通墨段统计，排除孤立小数点 `.`/`,`（宽度 1-3px < minDashRun）冒充下划线横段
                var covered = 0
                var farGapCovered = 0
                var idx = 0
                while idx < spanAfter {
                    if colorDistance(raster.rgb(gx1 + idx, y), bg) >= inkThresh {
                        let runStart = idx
                        while idx < spanAfter && colorDistance(raster.rgb(gx1 + idx, y), bg) >= inkThresh {
                            idx += 1
                        }
                        let runLen = idx - runStart
                        covered += runLen
                        if runLen >= minDashRun {
                            for k in runStart..<idx {
                                if isFarInterCharGap[k] {
                                    farGapCovered += 1
                                }
                            }
                        }
                    } else {
                        idx += 1
                    }
                }
                // b) 虚线/skip-ink 下划线：远离 `gx1` 的多处字间空隙列被 `>= minDashRun` 的水平墨段贯穿填墨且整行覆盖率 >= 50%；
                //    若仅有单处远端空隙区（如短小数 `±2.5`），须该空隙区每一列都被完整贯通，防小数点粘连前数字误拒合法 `±2.5`。
                let gapCoveredOk = gapRegions >= 2
                    ? (farGapCovered * 100 >= farGapCols * 50)
                    : (farGapCovered == farGapCols)
                if farGapCols >= 2 && farGapCovered >= 2
                    && gapCoveredOk
                    && covered * 100 >= spanAfter * 50 {
                    return fail
                }
            }
        }
    }

    // 2) 底横杠上方优先查找完全无墨的水平空白隔离行；
    //    若在小字号常规体/CoreText 13px 粗体（`gh <= 10 && botBarH <= 2`）中 `+` 竖笔直抵底横杠（无空行），则启用更严格的对称齐边零间隙分支。
    var gapRow = -1
    let gapSearchLo = max(2, botBarStart - max(3, gh / 4))
    if botBarStart - 1 >= gapSearchLo {
        for y in stride(from: botBarStart - 1, through: gapSearchLo, by: -1) {
            if rows[y].count == 0 {
                gapRow = y
                break
            }
        }
    }
    let zeroGapTight: Bool
    var upEnd: Int
    if gapRow >= 3 {
        if gapRow + 1 < botBarStart {
            for y in (gapRow + 1)..<botBarStart {
                if rows[y].count > 0 { return fail }
            }
        }
        zeroGapTight = false
        upEnd = gapRow - 1
        while upEnd >= 0 && rows[upEnd].count == 0 { upEnd -= 1 }
    } else if gh <= 10 && botBarH <= 2 && botBarStart >= 5 {
        zeroGapTight = true
        upEnd = botBarStart - 1
    } else {
        return fail
    }

    let upH = upEnd + 1
    guard upH >= 5 else { return fail }

    // 3) 上半部须为对称 `+` 十字：中部宽横杠 + 上下两端均为居中窄竖笔
    let upMidLo = max(1, upH / 5)
    let upMidHi = min(upH - 2, upH - 1 - max(1, upH / 5))
    guard upMidLo <= upMidHi else { return fail }

    var crossStart = -1
    var crossEnd = -1
    for y in upMidLo...upMidHi {
        if rows[y].span >= minBarSpan && rows[y].runs == 1 && rows[y].count * 100 >= rows[y].span * 72 {
            if crossStart < 0 { crossStart = y }
            crossEnd = y
        }
    }
    guard crossStart >= 1, crossEnd <= upEnd - 1 else { return fail }
    let crossH = crossEnd - crossStart + 1
    guard crossH <= max(4, upH * 45 / 100) else { return fail }
    for y in crossStart...crossEnd {
        guard rows[y].span >= minBarSpan && rows[y].runs == 1 && rows[y].count * 100 >= rows[y].span * 72 else {
            return fail
        }
    }

    let glyphCenterX = Double(gx0 + gx1 - 1) * 0.5
    let maxStemSpan = zeroGapTight ? max(2, (gw * 45) / 100) : max(2, Int((Double(gw) * 0.48).rounded(.up)))
    let maxCenterDrift = zeroGapTight ? max(1.0, Double(gw) * 0.20) : max(1.5, Double(gw) * 0.22)

    func checkStem(_ range: ClosedRange<Int>) -> Int {
        var stemRows = 0
        for y in range {
            let ri = rows[y]
            guard ri.count > 0, ri.runs == 1, ri.span <= maxStemSpan else { return -1 }
            let cx = Double(ri.left + ri.right) * 0.5
            guard abs(cx - glyphCenterX) <= maxCenterDrift else { return -1 }
            stemRows += 1
        }
        return stemRows
    }
    let topStemRows = checkStem(0...(crossStart - 1))
    let botStemRows = checkStem((crossEnd + 1)...upEnd)
    guard topStemRows >= 1, botStemRows >= 1 else { return fail }

    if zeroGapTight {
        // 零间隙紧贴分支严格校验：上下竖笔均 >=2 行且对称，十字横杠与底横杠宽度 >=85% 且严格齐边等宽（彻底排除 `士`/`土`/`t`/`₺`/`#`）
        guard crossH <= 2,
              topStemRows >= 2,
              botStemRows >= 2,
              abs(topStemRows - botStemRows) <= 1 else {
            return fail
        }
        let cr = rows[crossStart]
        let br = rows[botBarStart]
        guard cr.span * 100 >= gw * 85,
              br.span * 100 >= gw * 85,
              cr.left == br.left,
              cr.right == br.right,
              cr.span == br.span else {
            return fail
        }
    }

    let crossCenterX = Double(rows[crossStart].left + rows[crossStart].right) * 0.5
    let botCenterX = Double(rows[botBarStart].left + rows[botBarStart].right) * 0.5
    guard abs(crossCenterX - botCenterX) <= maxCenterDrift else { return fail }
    return (true, gx0, gx1, gy0, gy1, inkThresh, bg)
}

func leadingGlyphIsPlusMinus(_ line: OcrCandidateLine, in raster: Raster) -> Bool {
    inspectLeadingPlusMinusGlyph(line, in: raster).isPM
}

/// `[R7-P1-1 / QC-P1-1]` 统计首字形 `±` 右侧到小数点/逗号（或末尾 `%`）之前的整数位高字形数量及最宽单字形宽，
/// 用于无歧义区分 Vision「吞掉 `±`」与「把 `±` 误读为 `1`」：
/// - 兼容小数点 `.` 与欧陆小数逗号 `,`；
/// - 整数百分比（如 `±5%` / `±50%`）正确剔除末尾 `%`（含 `%` 拆成多水平片的情形），严防 `15% → ±15%` 静默篡改；
/// - 返回 `maxRunWidth`，在两数字水平粘连时拒绝误删首位 `'1'`。
private func countTallGlyphsAfterLeadingBeforeDecimal(
    line: OcrCandidateLine,
    afterX: Int,
    gy0: Int,
    gy1: Int,
    inkThresh: Int,
    bg: (Int, Int, Int),
    hasDecimal: Bool,
    hasTrailingPercent: Bool,
    in raster: Raster
) -> (count: Int, maxRunWidth: Int) {
    let x1 = min(raster.width, clampPixel((line.x + line.w).rounded(.up)))
    let y0 = max(0, clampPixel(line.y.rounded(.down)))
    let y1 = min(raster.height, clampPixel((line.y + line.h).rounded(.up)))
    let gh = max(1, gy1 - gy0)
    guard afterX < x1 else { return (0, 0) }

    var runs: [(x0: Int, x1: Int, top: Int, bot: Int)] = []
    var inRun = false
    var rx0 = 0
    var rTop = y1
    var rBot = y0
    for x in afterX..<x1 {
        var cTop = y1
        var cBot = y0
        for y in y0..<y1 {
            if colorDistance(raster.rgb(x, y), bg) >= inkThresh {
                if y < cTop { cTop = y }
                if y + 1 > cBot { cBot = y + 1 }
            }
        }
        if cBot > cTop {
            if !inRun {
                inRun = true
                rx0 = x
                rTop = cTop
                rBot = cBot
            } else {
                if cTop < rTop { rTop = cTop }
                if cBot > rBot { rBot = cBot }
            }
        } else if inRun {
            runs.append((rx0, x, rTop, rBot))
            inRun = false
        }
    }
    if inRun { runs.append((rx0, x1, rTop, rBot)) }

    // 整数百分比（无小数分隔符且以 `%` 结尾）时，从右端剥离末尾 `%` 字形（含可能拆开的左上圈/斜线/右下圈）。
    // 若最右 run 本身已是完整连通 `%` 字形，严禁继续向左剥离，避免把 `±11%`/`±21%` 紧邻 `%` 的窄数字 `'1'` 误删！
    var effectiveRuns = runs
    if !hasDecimal && hasTrailingPercent && !effectiveRuns.isEmpty {
        let lastRun = effectiveRuns.removeLast()
        let pctRight = lastRun.x1
        let lastH = lastRun.bot - lastRun.top
        let lastW = lastRun.x1 - lastRun.x0
        let lastIsCompletePercent = lastH >= max(5, gh * 60 / 100) && lastW >= max(5, gh * 55 / 100)
        if !lastIsCompletePercent {
            var curLeft = lastRun.x0
            var strippedTall = lastH >= max(5, gh * 60 / 100)
            let maxPctWidth = max(6, Int((Double(gh) * 1.05).rounded(.up)))
            while let prev = effectiveRuns.last,
                  curLeft - prev.x1 <= 2,
                  pctRight - prev.x0 <= maxPctWidth {
                let prevH = prev.bot - prev.top
                let isSmallRing = prevH < max(5, gh * 60 / 100)
                if isSmallRing {
                    curLeft = prev.x0
                    effectiveRuns.removeLast()
                    // 若已剥离斜线后再剥离左上小圈，说明整枚 `%` 已剥离完毕，立即中止
                    if strippedTall { break }
                } else if !strippedTall && effectiveRuns.count >= 2 {
                    // 仅允许剥离至多 1 片全高斜线体，绝不可再吃掉其左侧的数字字形
                    strippedTall = true
                    curLeft = prev.x0
                    effectiveRuns.removeLast()
                } else {
                    break
                }
            }
        }
    }

    var tallCount = 0
    var maxRunW = 0
    for r in effectiveRuns {
        let rh = r.bot - r.top
        let rw = r.x1 - r.x0
        // 遇到底部小圆点（`.`）或窄下伸小数逗号（`,`）即止，仅计小数点/逗号前的整数位数字字形
        let isLowDotOrComma = rh <= max(4, gh * 52 / 100) && rw <= max(3, gh * 45 / 100) && r.top >= gy0 + gh * 48 / 100
        if hasDecimal && isLowDotOrComma { break }
        if rh >= max(5, gh * 60 / 100) {
            tallCount += 1
            if rw > maxRunW { maxRunW = rw }
        }
    }
    return (tallCount, maxRunW)
}

/// 修正 Apple Vision 将无衬线 `±` 误读为 `‡`/`†`/`₺`/`士`/`#`/`+`/`t`/`=`/`*`/`1`/`I`/`l`/`$` 或直接吞掉 `±` 的数值单元格（仅当像素几何确认首字形确为 `±` 时修正）。
private func fixMisreadPlusMinusLeadingGlyph(chosen: [OcrCandidateLine], raster: Raster) -> [OcrCandidateLine] {
    let nonDigitConfusables: Set<Character> = Set(["‡", "†", "₺", "士", "#", "+", "t", "=", "*", "I", "l", "$"])
    var updated = chosen
    var changed = false
    for i in updated.indices {
        let line = updated[i]
        guard line.h <= 44.0 else { continue }
        let trimmed = line.text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.count >= 3, let first = trimmed.first else { continue }
        let isNonDigitConfusable = nonDigitConfusables.contains(first)
        let isLeadingDigit = first.isASCII && first.isNumber
        guard isNonDigitConfusable || isLeadingDigit else { continue }

        let fixedText: String
        let replaceFirst: Bool
        if isNonDigitConfusable {
            let rest = String(trimmed.dropFirst()).trimmingCharacters(in: .whitespaces)
            guard rest.filter(\.isNumber).count >= 1,
                  rest.contains(".") || rest.contains(",") || rest.contains("%"),
                  isWellFormedComparatorNumeric("+" + rest) else {
                continue
            }
            guard leadingGlyphIsPlusMinus(line, in: raster) else { continue }
            fixedText = "±" + String(trimmed.dropFirst())
            replaceFirst = true
        } else {
            let hasDecimal = trimmed.contains(".") || trimmed.contains(",")
            let hasPct = trimmed.hasSuffix("%")
            guard hasDecimal || hasPct,
                  isWellFormedComparatorNumeric("+" + trimmed) else {
                continue
            }
            let info = inspectLeadingPlusMinusGlyph(line, in: raster)
            guard info.isPM else { continue }
            let intPrefix = String(trimmed.prefix(while: { $0.isASCII && $0.isNumber }))
            guard !intPrefix.isEmpty else { continue }
            let gh = max(1, info.gy1 - info.gy0)
            let stats = countTallGlyphsAfterLeadingBeforeDecimal(
                line: line,
                afterX: info.gx1,
                gy0: info.gy0,
                gy1: info.gy1,
                inkThresh: info.inkThresh,
                bg: info.bg,
                hasDecimal: hasDecimal,
                hasTrailingPercent: hasPct,
                in: raster
            )
            let singleDigitWidthCap = Int((Double(gh) * 1.15).rounded(.up))
            if stats.count == intPrefix.count {
                // Vision 完整吞掉了前导 `±`（如 `±197.57% -> 197.57%`、`±77.48% -> 77.48%`、`±50% -> 50%`）：前置补回 `±`
                fixedText = "±" + trimmed
                replaceFirst = false
            } else if first == "1" && intPrefix.count >= 2 && stats.count == intPrefix.count - 1 && stats.maxRunWidth <= singleDigitWidthCap {
                // Vision 将前导 `±` 误读成 `1`（如 `±45.83% -> 145.83%`、`±5% -> 15%`），且后续无双数字粘连宽块：替换首字符为 `±`
                fixedText = "±" + String(trimmed.dropFirst())
                replaceFirst = true
            } else {
                continue
            }
        }

        var fixedWords = line.words
        if !fixedWords.isEmpty {
            if replaceFirst, fixedWords[0].text.first == first {
                fixedWords[0] = OcrWordBox(
                    text: "±" + String(fixedWords[0].text.dropFirst()),
                    x: fixedWords[0].x,
                    w: fixedWords[0].w
                )
            } else if !replaceFirst {
                fixedWords[0] = OcrWordBox(
                    text: "±" + fixedWords[0].text,
                    x: fixedWords[0].x,
                    w: fixedWords[0].w
                )
            }
        }
        updated[i] = OcrCandidateLine(
            text: fixedText,
            normalizedBox: line.normalizedBox,
            x: line.x,
            y: line.y,
            w: line.w,
            h: line.h,
            confidence: line.confidence,
            words: fixedWords
        )
        changed = true
    }
    return changed ? updated : chosen
}

/// 阶段二漏检补救（仅在大图且允许完整多遍时启用）：
/// - `[P2-4]` 先将相邻宽松行距集群合批，再按水平空白谷拆成 `<= 240px` 可 2× 放大的子条；
/// - 超宽漏检块走水平重叠瓦片并行识别 + 跨缝拼接；
/// - `[P1-3 / R2-P2-2 / R2-P2-3]` 双语并行择优，并在图表零有效产出且已有充足正文时跳过无谓 `auto: true`，
///   同时对「混排卡片中仅命中少数中文行而大部切片仍未覆盖」的情形定向补跑 `auto: true` 并合并新增外文行；
/// - 纵跨多行的低置信/纯标点可疑窄高框与宽图 1× 低清微字框不遮挡补救也不拦截 2× 高清结果；高置信结构化金额/币种/量纲数值在非乱码切片内正常救回。
private func rescueMissedLines(
    cg: CGImage,
    raster: Raster,
    existing: [OcrCandidateLine],
    languages: [String],
    automatic: Bool,
    allowBilingualSelection: Bool,
    thirdPassAllowed: Bool,
    startedAt: Date,
    hasTransparency: Bool = false,
    maxRegionCropW: Int = 0
) -> [OcrCandidateLine] {
    guard Date().timeIntervalSince(startedAt) < 15.0 else { return [] }
    let fullW = Double(cg.width)
    let fullH = Double(cg.height)
    let trustedExisting = existing.filter {
        !isSuspiciousTallColumnBox($0)
            && !isUnderResolvedWideMicroBox($0, in: raster, maxRegionCropW: maxRegionCropW)
    }
    let covered = trustedExisting.map { line in
        PixelRect(
            x: clampPixel(line.x.rounded(.down)),
            y: clampPixel(line.y.rounded(.down)),
            w: max(1, clampPixel(line.w.rounded(.up))),
            h: max(1, clampPixel(line.h.rounded(.up)))
        )
    }
    let rawClusters = findUncoveredTextClusters(raster, covered: covered, maxClusters: 256)
    guard !rawClusters.isEmpty else { return [] }
    // 常规 <=24 簇时保持逐簇紧裁剪（每条单行独立 2× 放大召回最高）；超过 24 簇时合批压缩防截断丢末行或丢窄单元格（如 4K 5×12 报价表 60 格）
    var batchedClusters = rawClusters.count > 24
        ? batchUncoveredClusters(rawClusters, maxGapY: 64, maxBatchH: 180)
        : rawClusters
    // 若合批后仍超 24 块（如 15 列宽表格），按 x 升序抗纵坐标抖动做同带左邻水平合并至 <=1400px 宽，避免 24 片上限截断右侧列
    if batchedClusters.count > 24 {
        batchedClusters = mergeHorizontalBandClusters(batchedClusters, maxGapX: 140, maxWidth: 1400)
    }

    var slices: [PixelRect] = []
    for cluster in batchedClusters {
        let sub = buildRescueSlices(raster, cluster: cluster, maxSliceH: 240)
        for s in sub {
            slices.append(s)
            if slices.count >= 24 { break }
        }
        if slices.count >= 24 { break }
    }
    guard !slices.isEmpty else { return [] }

    let sliceQueue = OperationQueue()
    sliceQueue.maxConcurrentOperationCount = 4
    sliceQueue.qualityOfService = .userInitiated
    let tileQueue = OperationQueue()
    tileQueue.maxConcurrentOperationCount = 4
    tileQueue.qualityOfService = .userInitiated

    struct SliceStat {
        var rawMultiLetter: Int = 0
        var rejectedGibberish: Int = 0
    }

    func runSlices(_ targetSlices: [PixelRect], langs: [String], auto: Bool) -> (kept: [OcrCandidateLine], stats: [SliceStat]) {
        final class SliceCollector: @unchecked Sendable {
            let lock = NSLock()
            var perSlice: [[OcrCandidateLine]]
            init(count: Int) { self.perSlice = Array(repeating: [], count: count) }
        }
        let collector = SliceCollector(count: targetSlices.count)
        let group = DispatchGroup()
        for (idx, slice) in targetSlices.enumerated() {
            if Date().timeIntervalSince(startedAt) >= 20.0 { break }
            group.enter()
            sliceQueue.addOperation {
                defer { group.leave() }
                if Date().timeIntervalSince(startedAt) >= 20.0 { return }
                let found = recognizeRescueSlice(
                    cg: cg, slice: slice, raster: raster,
                    languages: langs, automatic: auto,
                    fullW: fullW, fullH: fullH, operationQueue: tileQueue,
                    hasTransparency: hasTransparency
                )
                collector.lock.lock()
                collector.perSlice[idx] = found
                collector.lock.unlock()
            }
        }
        group.wait()

        // [R3-P2-1 / R3-P2-2] 按切片独立统计多字母非乱码产出与乱码拒收数：
        // - 纯数字刻度（`0`/`25`/`100`）与单字符杂点不计入 rawMultiLetter，避免图表刻度触发慢速 auto: true；
        // - 某一张图表切片产生乱码拒收，绝不全局否决同页另一张外文/混排卡片切片的 auto: true 补救，同时禁止该图表切片泄出纯数字刻度。
        var stats = Array(repeating: SliceStat(), count: targetSlices.count)
        var allLines: [OcrCandidateLine] = []
        for (idx, sliceLines) in collector.perSlice.enumerated() {
            for line in sliceLines {
                if trustedExisting.contains(where: { linesOverlap($0, line, threshold: 0.35) }) { continue }
                if isAllBoxLike(line.text) { continue }
                if isLikelyGibberishRescue(line.text) {
                    stats[idx].rejectedGibberish += 1
                    continue
                }
                if letterCounts(line.text).all >= 2 {
                    stats[idx].rawMultiLetter += 1
                }
            }
            if stats[idx].rejectedGibberish > 0 {
                allLines.append(contentsOf: sliceLines.filter { letterCounts($0.text).all >= 2 })
            } else {
                allLines.append(contentsOf: sliceLines)
            }
        }

        // 统一去重、质量过滤与防幻觉校验
        let wrapped = allLines.map { RegionCandidate(line: $0, interiorMargin: 32.0, isOwner: true) }
        let deduped = mergeRegionLines(wrapped, fullWidth: fullW, fullHeight: fullH)
        var kept: [OcrCandidateLine] = []
        for line in deduped {
            if trustedExisting.contains(where: { linesOverlap($0, line, threshold: 0.35) }) { continue }
            if kept.contains(where: { linesOverlap($0, line, threshold: 0.35) }) { continue }
            if isAllBoxLike(line.text) { continue }
            if isLikelyGibberishRescue(line.text) { continue }
            let counts = letterCounts(line.text)
            let strongEnough = (line.confidence >= 0.5 && counts.all >= 2)
                || (line.confidence >= 0.3 && counts.all >= 4)
                || isStrongNumericRescue(line)
            guard strongEnough else { continue }
            kept.append(line)
        }
        return (kept, stats)
    }

    func sliceNeedsAutoSupplement(_ slice: PixelRect, coveredBy lines: [OcrCandidateLine]) -> Bool {
        let inside = lines.filter { l in
            let cy = l.y + l.h * 0.5
            let cx = l.x + l.w * 0.5
            return cx >= Double(slice.x - 16) && cx <= Double(slice.right + 16)
                && cy >= Double(slice.y - 12) && cy <= Double(slice.bottom + 12)
        }
        if inside.isEmpty { return true }
        if slice.h >= 60 {
            let coveredH = inside.reduce(0.0) { $0 + $1.h }
            return coveredH < Double(slice.h) * 0.25
        }
        return false
    }

    func toPass(_ l: OcrCandidateLine) -> PassLine {
        PassLine(text: l.text, box: l.normalizedBox, confidence: l.confidence)
    }

    var picked: [OcrCandidateLine]
    let zhForCheck: [OcrCandidateLine]
    let enForCheck: [OcrCandidateLine]
    let pickedChinese: Bool
    var combinedStats = Array(repeating: SliceStat(), count: slices.count)

    if allowBilingualSelection {
        // [P1-3] 阶段一未确认中文（含阶段一为空，或阶段一仅扫出英文标题/时间戳）：双语并行补救并经 chooseRecognitionChoice 择优，
        // 英文页自动选 enRes 保持零假汉字，含英文顶栏的中文卡片/宽矮页自动选 zhRes 完整找回中文
        final class DualBox: @unchecked Sendable {
            var zh: (kept: [OcrCandidateLine], stats: [SliceStat]) = ([], [])
            var en: (kept: [OcrCandidateLine], stats: [SliceStat]) = ([], [])
        }
        let dual = DualBox()
        let dg = DispatchGroup()
        dg.enter()
        DispatchQueue.global(qos: .userInitiated).async {
            defer { dg.leave() }
            dual.zh = runSlices(slices, langs: ["zh-Hans", "en-US"], auto: false)
        }
        dg.enter()
        DispatchQueue.global(qos: .userInitiated).async {
            defer { dg.leave() }
            dual.en = runSlices(slices, langs: ["en-US", "zh-Hans"], auto: false)
        }
        dg.wait()
        zhForCheck = dual.zh.kept
        enForCheck = dual.en.kept
        for i in 0..<slices.count {
            let zs = i < dual.zh.stats.count ? dual.zh.stats[i] : SliceStat()
            let es = i < dual.en.stats.count ? dual.en.stats[i] : SliceStat()
            combinedStats[i] = SliceStat(
                rawMultiLetter: zs.rawMultiLetter + es.rawMultiLetter,
                rejectedGibberish: zs.rejectedGibberish + es.rejectedGibberish
            )
        }
        let choice = chooseRecognitionChoice(chineseFirst: zhForCheck, englishFirst: enForCheck, line: toPass)
        picked = choice?.lines ?? enForCheck
        pickedChinese = choice?.pickedChinese ?? false
    } else {
        let single = runSlices(slices, langs: languages, auto: automatic)
        picked = single.kept
        zhForCheck = (languages.first == "zh-Hans") ? single.kept : []
        enForCheck = (languages.first == "en-US") ? single.kept : []
        pickedChinese = languages.first == "zh-Hans" && !single.kept.isEmpty
        combinedStats = single.stats
    }

    if !automatic && thirdPassAllowed && Date().timeIntervalSince(startedAt) < 18.0 {
        let lowConfShare = picked.isEmpty
            ? 1.0
            : Double(picked.filter { $0.confidence < 0.5 }.count) / Double(picked.count)
        func sliceEligibleForAuto(_ idx: Int) -> Bool {
            let slice = slices[idx]
            let st = idx < combinedStats.count ? combinedStats[idx] : SliceStat()
            if trustedExisting.count < 4 { return true }
            if horizontalTextValleys(raster, in: slice).count >= 2 { return true }
            return st.rawMultiLetter > 0 && st.rejectedGibberish == 0
        }
        if picked.isEmpty {
            let autoTargets = slices.indices.filter(sliceEligibleForAuto).map { slices[$0] }
            if !autoTargets.isEmpty {
                let autoRes = runSlices(autoTargets, langs: ["en-US", "zh-Hans"], auto: true).kept
                if hasForeignText(autoRes.map(toPass), imageHeight: fullH, tiny: false, chineseFirst: zhForCheck.map(toPass), englishFirst: enForCheck.map(toPass)) {
                    picked = autoRes
                }
            }
        } else {
            let shouldTryLowConf = allowBilingualSelection && !pickedChinese && lowConfShare >= 0.5
            let uncoveredAutoSlices = slices.indices.filter { idx in
                sliceNeedsAutoSupplement(slices[idx], coveredBy: picked) && sliceEligibleForAuto(idx)
            }.map { slices[$0] }
            if shouldTryLowConf {
                let autoRes = runSlices(slices, langs: ["en-US", "zh-Hans"], auto: true).kept
                if hasForeignText(autoRes.map(toPass), imageHeight: fullH, tiny: false, chineseFirst: zhForCheck.map(toPass), englishFirst: enForCheck.map(toPass)) {
                    picked = autoRes
                }
            } else if !uncoveredAutoSlices.isEmpty {
                let autoRes = runSlices(uncoveredAutoSlices, langs: ["en-US", "zh-Hans"], auto: true).kept
                let extra = autoRes.filter { cand in
                    !picked.contains(where: { linesOverlap($0, cand, threshold: 0.35) })
                }
                if !extra.isEmpty && hasForeignText(extra.map(toPass), imageHeight: fullH, tiny: false, chineseFirst: zhForCheck.map(toPass), englishFirst: enForCheck.map(toPass)) {
                    picked.append(contentsOf: extra)
                    picked.sort(by: readingOrderBefore)
                }
            }
        }
    }

    return picked
}

func recognizeImage(_ cg: CGImage, startedAt: Date, environment: [String: String]) -> Result<[[String: Any]], OcrFailure> {
    let width = CGFloat(cg.width)
    let height = CGFloat(cg.height)
    let megapixels = Double(width * height) / 1_000_000
    let thirdPassAllowed = environment["SENSE_OCR_PASSES"] != "2"
    let thirdPassBudgetOverride = environment["SENSE_OCR_THIRD_PASS_BUDGET_MS"].flatMap(Double.init).map { $0 / 1000 }
    let needsLargePartition = cg.width > bandedOcrMaxWidth || cg.height > bandedOcrMaxHeight
    // 仅在非分带小选区（<=1280×820 且 <=0.25MP 且无超时覆写）时并发预跑第三遍；扁长/细高选区（如 1400×160）必须走标准第三遍分支
    let canPreflightAutomatic = !needsLargePartition && thirdPassAllowed && megapixels <= tinyImageMaxMegapixels && thirdPassBudgetOverride == nil

    let state = ConcurrentOcrState()
    let visionQueue = OperationQueue()
    visionQueue.maxConcurrentOperationCount = 4
    visionQueue.qualityOfService = .userInitiated
    let regions: [OcrRegionSpec]
    let firstPassStarted = Date()

    // [R2-P1-1 / R2-P2-1 / R2-P3-1] 入口一次性检测透明像素与紧致步长：
    // - 含真实透明像素（无论大小图）统一铺中性灰合成，确保透明底黑/白字均高对比可读；
    // - 非紧密步长图（如外部传入 cropping 视图）先紧致拷贝防 CoreImage SIGBUS；
    // - 全不透明紧致 RGBA（含 6K XDR）零拷贝直通，且向下游显式透传 hasTransparency: false 彻底消除重复位图拷贝。
    let imageHasTransparency = cgHasTransparentPixels(cg)
    let isTightlyPacked = cgIsTightlyPacked(cg)
    let workCG: CGImage
    if (imageHasTransparency || !isTightlyPacked),
       let materialized = materializeCrop(cg, rect: PixelRect(x: 0, y: 0, w: cg.width, h: cg.height), scale: 1, hasTransparency: imageHasTransparency) {
        workCG = materialized
    } else {
        workCG = cg
    }

    if needsLargePartition {
        // 大图先构建一次 Raster（<15ms），供内容感知分带、漏检扫描与最终样式分析全程共用
        let preRaster = Raster(cgImage: workCG, hasTransparency: false)
        state.raster = preRaster
        regions = planOcrRegions(width: workCG.width, height: workCG.height, raster: preRaster)

        let group = DispatchGroup()
        let queue = DispatchQueue.global(qos: .userInitiated)
        group.enter()
        queue.async {
            defer { group.leave() }
            switch runVisionPass(cg: workCG, regions: regions, languages: ["zh-Hans", "en-US"], automatic: false, operationQueue: visionQueue, hasTransparency: false) {
            case .success(let res):
                state.lock.lock()
                state.chineseUsable = res.usable
                state.chineseAll = res.all
                if let err = res.firstError { state.chineseErr = err }
                state.lock.unlock()
            case .failure(let err):
                state.lock.lock()
                state.chineseErr = err
                state.lock.unlock()
            }
        }
        group.enter()
        queue.async {
            defer { group.leave() }
            switch runVisionPass(cg: workCG, regions: regions, languages: ["en-US", "zh-Hans"], automatic: false, operationQueue: visionQueue, hasTransparency: false) {
            case .success(let res):
                state.lock.lock()
                state.englishUsable = res.usable
                if let err = res.firstError { state.englishErr = err }
                state.lock.unlock()
            case .failure(let err):
                state.lock.lock()
                state.englishErr = err
                state.lock.unlock()
            }
        }
        group.wait()
    } else {
        let full = PixelRect(x: 0, y: 0, w: workCG.width, h: workCG.height)
        regions = [OcrRegionSpec(crop: full, owner: full, cutsTop: false, cutsBottom: false, cutsLeft: false, cutsRight: false)]
        let fullW = Double(workCG.width)
        let fullH = Double(workCG.height)
        DispatchQueue.concurrentPerform(iterations: canPreflightAutomatic ? 4 : 3) { idx in
            let localHandler = VNImageRequestHandler(cgImage: workCG, options: [:])
            switch idx {
            case 0:
                let req = makeTextRequest(languages: ["zh-Hans", "en-US"])
                do {
                    try localHandler.perform([req])
                    let all = extractCandidateLines(from: req, crop: full, fullWidth: fullW, fullHeight: fullH, minConfidence: 0.0)
                    let usable = all.filter { $0.confidence >= 0.3 }
                    state.lock.lock()
                    state.chineseAll = all
                    state.chineseUsable = usable
                    state.lock.unlock()
                } catch {
                    state.lock.lock()
                    state.chineseErr = error
                    state.lock.unlock()
                }
            case 1:
                let req = makeTextRequest(languages: ["en-US", "zh-Hans"])
                do {
                    try localHandler.perform([req])
                    let usable = extractCandidateLines(from: req, crop: full, fullWidth: fullW, fullHeight: fullH, minConfidence: 0.3)
                    state.lock.lock()
                    state.englishUsable = usable
                    state.lock.unlock()
                } catch {
                    state.lock.lock()
                    state.englishErr = error
                    state.lock.unlock()
                }
            case 2:
                let r = Raster(cgImage: workCG, hasTransparency: false)
                state.lock.lock()
                state.raster = r
                state.lock.unlock()
            case 3:
                let req = makeTextRequest(languages: ["en-US", "zh-Hans"], automatic: true)
                let ok = (try? localHandler.perform([req])) != nil
                let usable = ok ? extractCandidateLines(from: req, crop: full, fullWidth: fullW, fullHeight: fullH, minConfidence: 0.3) : nil
                state.lock.lock()
                state.autoPerformed = ok
                state.autoUsable = usable
                state.lock.unlock()
            default:
                break
            }
        }
    }
    let firstPassSeconds = Date().timeIntervalSince(firstPassStarted)

    let performError = state.chineseErr ?? state.englishErr
    let raster = state.raster
    let chineseLines = state.chineseUsable
    let englishLines = state.englishUsable

    func passLine(_ item: OcrCandidateLine) -> PassLine {
        PassLine(text: item.text, box: item.normalizedBox, confidence: item.confidence)
    }

    guard let choice = chooseRecognitionChoice(chineseFirst: chineseLines, englishFirst: englishLines, line: passLine) else {
        return .failure(OcrFailure(message: "OCR 失败: \(performError.map { "\($0)" } ?? "没有识别结果")"))
    }
    var chosen = choice.lines
    let chosenIsChinese = choice.pickedChinese

    let chineseForTrigger = chineseLines.map { $0.map(passLine) }
    let englishForTrigger = englishLines.map { $0.map(passLine) }
    let chosenForTrigger = chosen.map(passLine)
    let chineseEverything: [PassLine] = (state.chineseAll ?? []).map(passLine)

    var detectedRectCount = -1
    func detectTextRects() -> [CGRect] {
        let detectHandler = VNImageRequestHandler(cgImage: workCG, options: [:])
        let detector = VNDetectTextRectanglesRequest()
        let rects = (try? detectHandler.perform([detector])) != nil ? (detector.results ?? []).map { $0.boundingBox } : []
        detectedRectCount = rects.count
        return rects
    }

    final class AutomaticPassOutcome: @unchecked Sendable {
        var lines: [OcrCandidateLine]?
    }

    var usedAutomatic = false
    var automaticTimedOut = false
    let triedAutomatic = thirdPassAllowed && canAffordAutomaticPass(firstPassSeconds: firstPassSeconds)
        && shouldTryAutomaticLanguage(
            chineseFirst: chineseForTrigger, englishFirst: englishForTrigger,
            chosen: chosenForTrigger, chosenIsChinese: chosenIsChinese,
            megapixels: megapixels, textRects: detectTextRects
        )
    if triedAutomatic {
        if canPreflightAutomatic && (state.autoPerformed || state.autoUsable != nil) {
            if state.autoPerformed,
               let lines = state.autoUsable,
               hasForeignText(lines.map(passLine), imageHeight: Double(height), tiny: megapixels <= tinyImageMaxMegapixels, chineseFirst: chineseEverything, englishFirst: englishForTrigger ?? []) {
                chosen = lines
                usedAutomatic = true
            }
        } else {
            let outcome = AutomaticPassOutcome()
            let cancelFlag = AtomicCancelFlag()
            let budget = thirdPassBudgetOverride ?? max(0, automaticPassDeadlineSeconds - Date().timeIntervalSince(startedAt))
            if finishesWithin(budget, {
                let autoQueue = OperationQueue()
                autoQueue.maxConcurrentOperationCount = 4
                autoQueue.qualityOfService = .userInitiated
                if case .success(let res) = runVisionPass(cg: workCG, regions: regions, languages: ["en-US", "zh-Hans"], automatic: true, operationQueue: autoQueue, hasTransparency: false, cancelFlag: cancelFlag) {
                    outcome.lines = res.usable
                }
            }) {
                if let lines = outcome.lines,
                   hasForeignText(lines.map(passLine), imageHeight: Double(height), tiny: megapixels <= tinyImageMaxMegapixels, chineseFirst: chineseEverything, englishFirst: englishForTrigger ?? []) {
                    chosen = lines
                    usedAutomatic = true
                }
            } else {
                cancelFlag.cancel()
                automaticTimedOut = true
            }
        }
    }

    // 小区域/细长单行留白 2× 复读：原生 1:1 在紧贴边界的小图（如按钮、单词、细条单行）上容易漏识、低置信度、裁掉首尾字母或把单行切碎。
    // 仅在非分带小图且原生结果为空、低置信度、细条切碎或极小紧裁图时触发，绝不拖慢或破坏正常大图/多行截图。
    if !needsLargePartition, let raster = raster {
        let isSmallOrThin = (workCG.width <= 480 && workCG.height <= 220) || workCG.height <= 64 || workCG.width <= 120
        let isTinyTight = workCG.width <= 180 && workCG.height <= 72
        let rawAvgConf: Double = chosen.isEmpty
            ? 0.0
            : chosen.reduce(0.0) { $0 + Double($1.confidence) } / Double(chosen.count)
        let shatteredThinStrip = workCG.height <= 48 && chosen.count >= 2
        let needsSmallRescue = isSmallOrThin && (chosen.isEmpty || rawAvgConf < 0.85 || shatteredThinStrip || isTinyTight)
        if needsSmallRescue, let padded = runSmallCropPaddedPass(cg: workCG, raster: raster, thirdPassAllowed: thirdPassAllowed), !padded.lines.isEmpty {
            let padAvgConf = padded.lines.reduce(0.0) { $0 + Double($1.confidence) } / Double(padded.lines.count)
            let rawLetters = readableLetterCount(chosen)
            let padLetters = readableLetterCount(padded.lines)
            let shouldAdopt: Bool
            if chosen.isEmpty {
                shouldAdopt = true
            } else if shatteredThinStrip && padded.lines.count < chosen.count && padAvgConf >= rawAvgConf - 0.05 && padLetters >= rawLetters {
                shouldAdopt = true
            } else if padAvgConf > rawAvgConf + 0.05 && padLetters >= rawLetters {
                shouldAdopt = true
            } else if padAvgConf >= 0.85 && rawAvgConf < 0.55 && padLetters >= 2 && padLetters + 2 >= rawLetters {
                shouldAdopt = true
            } else if isTinyTight && padLetters > rawLetters && padAvgConf >= rawAvgConf {
                shouldAdopt = true
            } else {
                shouldAdopt = false
            }
            if shouldAdopt {
                chosen = padded.lines
                usedAutomatic = usedAutomatic || padded.usedAutomatic
            }
        }
    }

    // [P1-1] 阶段二漏检补救仅在大图（> 1280×820）且未指定 SENSE_OCR_PASSES=2 时执行，确保小图零额外耗时与零图表误识
    var rescuedCount = 0
    if needsLargePartition && thirdPassAllowed, let raster = raster {
        // [P1-3] 只要阶段一未确认中文且未采用自动语言（含阶段一为空，或阶段一仅读出英文标题而漏掉下方中文正文），
        // 阶段二即做中/英双语并行择优，绝不锁死英文删光中文
        let allowBilingual = !usedAutomatic && !chosenIsChinese
        let rescueLanguages = (!usedAutomatic && chosenIsChinese) ? ["zh-Hans", "en-US"] : ["en-US", "zh-Hans"]
        let maxRegionCropW = regions.map(\.crop.w).max() ?? workCG.width
        let rescued = rescueMissedLines(
            cg: workCG,
            raster: raster,
            existing: chosen,
            languages: rescueLanguages,
            automatic: usedAutomatic,
            allowBilingualSelection: allowBilingual,
            thirdPassAllowed: thirdPassAllowed,
            startedAt: startedAt,
            hasTransparency: false,
            maxRegionCropW: maxRegionCropW
        )
        if !rescued.isEmpty {
            let reconciled = reconcileSuspiciousTallBoxes(
                chosen: chosen,
                rescued: rescued,
                raster: raster,
                maxRegionCropW: maxRegionCropW
            )
            chosen = reconciled.chosen
            rescuedCount = reconciled.keptRescued.count
            if !reconciled.keptRescued.isEmpty {
                chosen.append(contentsOf: reconciled.keptRescued)
                chosen.sort(by: readingOrderBefore)
            }
        }
    }
    if thirdPassAllowed {
        chosen = recheckAmbiguousSmallCurrencyCells(
            cg: workCG,
            chosen: chosen,
            startedAt: startedAt
        )
        chosen = recheckCurrencyPercentConflictCells(
            cg: workCG,
            chosen: chosen,
            startedAt: startedAt
        )
        if let raster = raster {
            chosen = fixMisreadPlusMinusLeadingGlyph(chosen: chosen, raster: raster)
        }
    }

    if environment["SENSE_OCR_TRACE"] != nil {
        FileHandle.standardError.write("trace: rects=\(detectedRectCount) triedAutomatic=\(triedAutomatic) usedAutomatic=\(usedAutomatic) timedOut=\(automaticTimedOut) regions=\(regions.count) rescued=\(rescuedCount)\n".data(using: .utf8)!)
    }

    var out: [[String: Any]] = []
    for item in chosen {
        let x = item.x
        let y = item.y
        let w = item.w
        let h = item.h
        guard [x, y, w, h, Double(item.confidence)].allSatisfy({ $0.isFinite }) else { continue }
        var line: [String: Any] = [
            "text": item.text,
            "x": x,
            "y": y,
            "w": w,
            "h": h,
            "conf": Double(item.confidence),
        ]

        if !item.words.isEmpty {
            line["words"] = item.words.map { word -> [String: Any] in
                ["t": word.text, "x": word.x, "w": word.w]
            }
        }

        if let raster = raster,
           let style = analyzeLine(raster, box: PixelRect(
               x: clampPixel(x.rounded(.down)), y: clampPixel(y.rounded(.down)),
               w: clampPixel(w.rounded(.up)), h: clampPixel(h.rounded(.up))
           )) {
            line["bg"] = [style.bg.0, style.bg.1, style.bg.2]
            if let fg = style.fg { line["fg"] = [fg.0, fg.1, fg.2] }
            if let ink = style.ink {
                line["ink"] = ["x": ink.x, "y": ink.y, "w": ink.w, "h": ink.h]
                line["room"] = style.room
                line["room_left"] = style.roomLeft
            }
            if let cover = style.cover { line["cover"] = ["x": cover.x, "y": cover.y, "w": cover.w, "h": cover.h] }
        }
        out.append(line)
    }
    return .success(out)
}

func emitJsonLine(_ obj: Any) {
    guard let data = try? JSONSerialization.data(withJSONObject: obj, options: []) else { return }
    FileHandle.standardOutput.write(data)
    FileHandle.standardOutput.write(Data([0x0A]))
    fflush(stdout)
}

func loadCGImage(fromFile path: String) -> CGImage? {
    let url = URL(fileURLWithPath: path)
    guard let src = CGImageSourceCreateWithURL(url as CFURL, nil) else {
        return nil
    }
    return CGImageSourceCreateImageAtIndex(src, 0, nil)
}

func writePNG(cgImage: CGImage, to url: URL) -> Bool {
    guard let dest = CGImageDestinationCreateWithURL(url as CFURL, UTType.png.identifier as CFString, 1, nil) else {
        return false
    }
    CGImageDestinationAddImage(dest, cgImage, nil)
    return CGImageDestinationFinalize(dest)
}

/// 冻结单个显示器当前屏幕画面（先用 CGDisplayCreateImage 直取，取不到时退回 screencapture -x -R）。
func snapshotDisplay(_ screen: NSScreen, topLeftRect: CGRect) -> CGImage? {
    if let num = screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber {
        let displayID = CGDirectDisplayID(num.uint32Value)
        if let cg = CGDisplayCreateImage(displayID) {
            return cg
        }
    }
    let tmp = FileManager.default.temporaryDirectory.appendingPathComponent("sense-freeze-\(ProcessInfo.processInfo.processIdentifier)-\(UUID().uuidString).png")
    defer { try? FileManager.default.removeItem(at: tmp) }
    let proc = Process()
    proc.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
    let rx = Int(topLeftRect.origin.x.rounded())
    let ry = Int(topLeftRect.origin.y.rounded())
    let rw = max(1, Int(topLeftRect.size.width.rounded()))
    let rh = max(1, Int(topLeftRect.size.height.rounded()))
    proc.arguments = ["-x", "-R", "\(rx),\(ry),\(rw),\(rh)", tmp.path]
    proc.standardOutput = FileHandle.nullDevice
    proc.standardError = FileHandle.nullDevice
    guard (try? proc.run()) != nil else { return nil }
    proc.waitUntilExit()
    guard proc.terminationStatus == 0 else { return nil }
    return loadCGImage(fromFile: tmp.path)
}

func prewarmVisionInBackground() {
    DispatchQueue.global(qos: .userInitiated).async {
        guard let space = CGColorSpace(name: CGColorSpace.sRGB),
              let ctx = CGContext(
                data: nil, width: 16, height: 16, bitsPerComponent: 8, bytesPerRow: 0, space: space,
                bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue
              ) else { return }
        ctx.setFillColor(red: 1, green: 1, blue: 1, alpha: 1)
        ctx.fill(CGRect(x: 0, y: 0, width: 16, height: 16))
        guard let tiny = ctx.makeImage() else { return }
        let req = makeTextRequest(languages: ["en-US", "zh-Hans"])
        let h = VNImageRequestHandler(cgImage: tiny, options: [:])
        _ = try? h.perform([req])
    }
}

func bannerTopY(topSafeInset: CGFloat) -> CGFloat {
    max(20, topSafeInset + 10)
}

final class SelectionWindow: NSWindow {
    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { true }
}

final class FrozenSelectionView: NSView {
    private var frozenImage: NSImage?
    private var cgImage: CGImage?
    let screenTopLeft: CGRect
    private let topSafeInset: CGFloat
    private weak var coordinator: CaptureCoordinator?
    private(set) var hoveredWindowRect: CGRect?
    private var lockedHoverRect: CGRect?
    private var dragStart: CGPoint?
    private var dragCurrent: CGPoint?
    private var isDragging = false
    private var hasExceededDragSlop = false
    private var trackingArea: NSTrackingArea?

    var isCurrentlyDragging: Bool { isDragging }

    override var isFlipped: Bool { true }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
    override var acceptsFirstResponder: Bool { true }

    init(
        frame: NSRect,
        cgImage: CGImage,
        screenTopLeft: CGRect,
        topSafeInset: CGFloat = 0,
        coordinator: CaptureCoordinator
    ) {
        self.cgImage = cgImage
        self.frozenImage = NSImage(cgImage: cgImage, size: frame.size)
        self.screenTopLeft = screenTopLeft
        self.topSafeInset = topSafeInset
        self.coordinator = coordinator
        super.init(frame: frame)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError() }

    func releaseImage() {
        frozenImage = nil
        cgImage = nil
    }

    func setHoveredWindowRect(_ rect: CGRect?) {
        let normalized = rect?.standardized
        guard hoveredWindowRect != normalized else { return }
        hoveredWindowRect = normalized
        needsDisplay = true
    }

    override func updateTrackingAreas() {
        if let existing = trackingArea {
            removeTrackingArea(existing)
        }
        let area = NSTrackingArea(
            rect: .zero,
            options: [.mouseMoved, .mouseEnteredAndExited, .activeAlways, .inVisibleRect],
            owner: self,
            userInfo: nil
        )
        addTrackingArea(area)
        trackingArea = area
        super.updateTrackingAreas()
    }

    override func resetCursorRects() {
        addCursorRect(bounds, cursor: .crosshair)
    }

    private func fillMaskOutside(_ sel: CGRect) {
        NSColor(white: 0, alpha: 0.36).setFill()
        NSRect(x: 0, y: 0, width: bounds.width, height: sel.minY).fill()
        NSRect(x: 0, y: sel.maxY, width: bounds.width, height: bounds.height - sel.maxY).fill()
        NSRect(x: 0, y: sel.minY, width: sel.minX, height: sel.height).fill()
        NSRect(x: sel.maxX, y: sel.minY, width: bounds.width - sel.maxX, height: sel.height).fill()
    }

    override func draw(_ dirtyRect: NSRect) {
        guard let img = frozenImage else { return }
        img.draw(in: bounds, from: .zero, operation: .copy, fraction: 1.0, respectFlipped: true, hints: nil)

        if isDragging && hasExceededDragSlop, let s = dragStart, let e = dragCurrent {
            let x = min(s.x, e.x)
            let y = min(s.y, e.y)
            let w = abs(e.x - s.x)
            let h = abs(e.y - s.y)
            let sel = CGRect(x: x, y: y, width: w, height: h).intersection(bounds)

            if !sel.isNull && !sel.isEmpty {
                fillMaskOutside(sel)

                NSColor(white: 0, alpha: 0.55).setStroke()
                let outer = NSBezierPath(rect: sel.insetBy(dx: -0.5, dy: -0.5))
                outer.lineWidth = 1
                outer.stroke()

                NSColor.white.withAlphaComponent(0.95).setStroke()
                let inner = NSBezierPath(rect: sel.insetBy(dx: 0.5, dy: 0.5))
                inner.lineWidth = 1
                inner.stroke()

                if sel.width >= 12 && sel.height >= 12 {
                    _ = drawPill("\(Int(sel.width.rounded())) × \(Int(sel.height.rounded()))", near: sel)
                }
            } else {
                NSColor(white: 0, alpha: 0.22).setFill()
                bounds.fill()
            }
            return
        }

        let activePre = (isDragging && !hasExceededDragSlop) ? lockedHoverRect : hoveredWindowRect
        if let rawPre = activePre {
            let pre = rawPre.intersection(bounds)
            if !pre.isNull && pre.width >= 12 && pre.height >= 12 {
                fillMaskOutside(pre)

                // 钉钉式窗口自动预选高亮框：内缩绘制保证最大化贴边窗口四边均完整可见
                NSColor(calibratedRed: 0.18, green: 0.52, blue: 0.98, alpha: 0.96).setStroke()
                let outer = NSBezierPath(rect: pre.insetBy(dx: 1.0, dy: 1.0))
                outer.lineWidth = 2.0
                outer.stroke()

                if pre.width > 8 && pre.height > 8 {
                    NSColor.white.withAlphaComponent(0.90).setStroke()
                    let inner = NSBezierPath(rect: pre.insetBy(dx: 2.5, dy: 2.5))
                    inner.lineWidth = 1.0
                    inner.stroke()
                }

                let pillRect = drawPill(
                    "\(Int(pre.width.rounded())) × \(Int(pre.height.rounded())) · 单击选定窗口",
                    near: pre
                )
                drawBanner("单击选定当前窗口 · 拖动自由框选 · Esc 取消", avoiding: pillRect)
                return
            }
        }

        NSColor(white: 0, alpha: 0.22).setFill()
        bounds.fill()
        drawBanner("移动预选窗口 · 拖动自由框选 · Esc 取消", avoiding: nil)
    }

    @discardableResult
    private func drawPill(_ text: String, near sel: CGRect) -> CGRect {
        let attrs: [NSAttributedString.Key: Any] = [
            .font: NSFont.monospacedDigitSystemFont(ofSize: 11, weight: .medium),
            .foregroundColor: NSColor.white,
        ]
        let size = (text as NSString).size(withAttributes: attrs)
        let padX: CGFloat = 8
        let padY: CGFloat = 3
        let pillW = size.width + padX * 2
        let pillH = size.height + padY * 2
        let y = sel.minY >= pillH + 6 ? sel.minY - pillH - 4 : min(bounds.height - pillH - 4, sel.maxY + 4)
        let x = min(max(4, sel.minX), max(4, bounds.width - pillW - 4))
        let pill = CGRect(x: x, y: y, width: pillW, height: pillH)
        NSColor(white: 0.08, alpha: 0.88).setFill()
        NSBezierPath(roundedRect: pill, xRadius: 5, yRadius: 5).fill()
        (text as NSString).draw(at: CGPoint(x: pill.minX + padX, y: pill.minY + padY), withAttributes: attrs)
        return pill
    }

    private func drawBanner(_ text: String, avoiding obstacle: CGRect?) {
        let attrs: [NSAttributedString.Key: Any] = [
            .font: NSFont.systemFont(ofSize: 12.5, weight: .medium),
            .foregroundColor: NSColor(white: 0.96, alpha: 1),
        ]
        let size = (text as NSString).size(withAttributes: attrs)
        let padX: CGFloat = 14
        let padY: CGFloat = 6
        let pillW = size.width + padX * 2
        let pillH = size.height + padY * 2
        let pill = CGRect(x: (bounds.width - pillW) / 2, y: bannerTopY(topSafeInset: topSafeInset), width: pillW, height: pillH)
        if let obs = obstacle, pill.insetBy(dx: -8, dy: -4).intersects(obs) {
            return
        }
        NSColor(white: 0.08, alpha: 0.86).setFill()
        NSBezierPath(roundedRect: pill, xRadius: pillH / 2, yRadius: pillH / 2).fill()
        (text as NSString).draw(at: CGPoint(x: pill.minX + padX, y: pill.minY + padY), withAttributes: attrs)
    }

    func clampedLocalPoint(_ event: NSEvent) -> CGPoint {
        let raw = convert(event.locationInWindow, from: nil)
        return CGPoint(x: min(max(raw.x, 0), bounds.width), y: min(max(raw.y, 0), bounds.height))
    }

    override func mouseMoved(with event: NSEvent) {
        guard !isDragging else { return }
        // 多显示器下 keyWindow 仍会收到移往副屏的越界 mouseMoved，忽略本屏外的坐标防止钳回主屏边缘打乱副屏预选
        let raw = convert(event.locationInWindow, from: nil)
        guard bounds.contains(raw) else { return }
        let globalPt = CGPoint(x: screenTopLeft.minX + raw.x, y: screenTopLeft.minY + raw.y)
        coordinator?.updateHover(globalPoint: globalPt)
    }

    override func mouseEntered(with event: NSEvent) {
        guard !isDragging else { return }
        let raw = convert(event.locationInWindow, from: nil)
        guard bounds.contains(raw) else { return }
        let globalPt = CGPoint(x: screenTopLeft.minX + raw.x, y: screenTopLeft.minY + raw.y)
        coordinator?.updateHover(globalPoint: globalPt)
    }

    override func mouseDown(with event: NSEvent) {
        let pt = clampedLocalPoint(event)
        // 若 coordinator 存在则以其权威查表结果为准（落点在空白桌面返回 nil 时立即清空陈旧预选，不回退旧框）
        let hoverAtDown = coordinator.map { $0.hoveredLocalRect(in: self, localPoint: pt) } ?? hoveredWindowRect
        hoveredWindowRect = hoverAtDown
        lockedHoverRect = hoverAtDown
        dragStart = pt
        dragCurrent = pt
        isDragging = true
        hasExceededDragSlop = false
        NSCursor.crosshair.set()
        needsDisplay = true
    }

    override func mouseDragged(with event: NSEvent) {
        guard isDragging, let start = dragStart else { return }
        let pt = clampedLocalPoint(event)
        dragCurrent = pt
        if !hasExceededDragSlop && hasPointerExceededDragSlop(start: start, current: pt) {
            hasExceededDragSlop = true
        }
        needsDisplay = true
    }

    override func mouseUp(with event: NSEvent) {
        guard isDragging, let start = dragStart else { return }
        let end = clampedLocalPoint(event)
        let outcome = resolvePointerRelease(
            start: start,
            end: end,
            exceededDragSlop: hasExceededDragSlop,
            lockedHoverRect: lockedHoverRect
        )
        isDragging = false
        dragStart = nil
        dragCurrent = nil
        hasExceededDragSlop = false
        lockedHoverRect = nil

        switch outcome {
        case .selectCustom(let s, let e):
            guard let cg = cgImage,
                  let sel = computeSelection(
                      start: s,
                      end: e,
                      screenTopLeft: screenTopLeft,
                      imageWidth: cg.width,
                      imageHeight: cg.height
                  ) else {
                // 放弃的极小拖框：刷新松手点的窗口预选并留在冻结屏幕重选
                hoveredWindowRect = coordinator?.hoveredLocalRect(in: self, localPoint: end)
                needsDisplay = true
                return
            }
            coordinator?.complete(selection: sel, screenImage: cg)

        case .selectPreselected(let pre):
            guard let cg = cgImage,
                  let sel = computeSelection(
                      start: pre.origin,
                      end: CGPoint(x: pre.maxX, y: pre.maxY),
                      screenTopLeft: screenTopLeft,
                      imageWidth: cg.width,
                      imageHeight: cg.height
                  ) else {
                hoveredWindowRect = coordinator?.hoveredLocalRect(in: self, localPoint: end)
                needsDisplay = true
                return
            }
            coordinator?.complete(selection: sel, screenImage: cg)

        case .stayInSelection:
            hoveredWindowRect = coordinator?.hoveredLocalRect(in: self, localPoint: end)
            needsDisplay = true
        }
    }

    override func rightMouseDown(with event: NSEvent) {
        coordinator?.cancel()
    }

    override func keyDown(with event: NSEvent) {
        // 吞掉空格（49）及其它键：禁止切到系统窗口模式、不发响铃
        let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        let isPeriod = event.charactersIgnoringModifiers == "." && flags.contains(.command)
        let isW = event.charactersIgnoringModifiers == "w" && flags.contains(.command)
        let isC = event.charactersIgnoringModifiers == "c" && flags.contains(.control)
        if event.keyCode == 53 || isPeriod || isW || isC {
            coordinator?.cancel()
        }
    }
}

final class CaptureCoordinator {
    var windows: [SelectionWindow] = []
    var views: [FrozenSelectionView] = []
    var candidateWindows: [CandidateWindow] = []
    private var primaryScreenHeight: CGFloat = 0
    private var eventMonitor: Any?
    private var becomeActiveObserver: NSObjectProtocol?
    private var resignObserver: NSObjectProtocol?
    private var workspaceActivateObserver: NSObjectProtocol?
    private var retryActivateWork: DispatchWorkItem?
    private var verifyActiveWork: DispatchWorkItem?
    private var hasBecomeActive = false
    private var focusStolenDuringStartup = false
    private var parentWatchdog: Timer?
    private var idleWatchdog: Timer?
    private var finished = false
    private let initialParentPid = getppid()
    private let priorFrontPid = NSWorkspace.shared.frontmostApplication?.processIdentifier ?? 0
    private let environment: [String: String]

    init(environment: [String: String]) {
        self.environment = environment
    }

    func hoveredLocalRect(in view: FrozenSelectionView, localPoint: CGPoint) -> CGRect? {
        let globalPt = CGPoint(
            x: view.screenTopLeft.minX + localPoint.x,
            y: view.screenTopLeft.minY + localPoint.y
        )
        return pickHoveredWindowRect(
            globalPoint: globalPt,
            candidates: candidateWindows,
            screenTopLeft: view.screenTopLeft
        )
    }

    func updateHover(globalPoint: CGPoint) {
        var matchedScreen = false
        for view in views {
            if !matchedScreen && screenContainsGlobalPoint(view.screenTopLeft, globalPoint, strict: true) {
                matchedScreen = true
                let rect = pickHoveredWindowRect(
                    globalPoint: globalPoint,
                    candidates: candidateWindows,
                    screenTopLeft: view.screenTopLeft
                )
                view.setHoveredWindowRect(rect)
            } else {
                view.setHoveredWindowRect(nil)
            }
        }
        if !matchedScreen {
            for view in views {
                if !matchedScreen && screenContainsGlobalPoint(view.screenTopLeft, globalPoint, strict: false) {
                    matchedScreen = true
                    let rect = pickHoveredWindowRect(
                        globalPoint: globalPoint,
                        candidates: candidateWindows,
                        screenTopLeft: view.screenTopLeft
                    )
                    view.setHoveredWindowRect(rect)
                }
            }
        }
    }

    func start() -> Never {
        let app = NSApplication.shared
        app.setActivationPolicy(.accessory)

        let screens = NSScreen.screens
        let primaryHeight = screens.first(where: { $0.frame.origin == .zero })?.frame.height ?? screens.first?.frame.height ?? 0
        self.primaryScreenHeight = primaryHeight
        var captures: [(screen: NSScreen, topLeft: CGRect, cg: CGImage)] = []
        for screen in screens {
            let topLeft = cocoaToTopLeftRect(screen.frame, primaryHeight: primaryHeight)
            if let cg = snapshotDisplay(screen, topLeftRect: topLeft) {
                captures.append((screen, topLeft, cg))
            }
        }
        guard !captures.isEmpty else {
            FileHandle.standardError.write("截不到屏幕画面（请检查屏幕录制权限）\n".data(using: .utf8)!)
            exit(2)
        }

        // 在创建我们自己的全屏 SelectionWindow 之前采集桌面窗口 Z 序快照，并排除本进程与宿主 SENSE 进程
        candidateWindows = collectOnScreenCandidateWindows(excludingPIDs: [getpid(), initialParentPid])

        // 后台预热 Vision，把冷启动藏进用户拖框时间里
        prewarmVisionInBackground()

        let mouseGlobal = NSEvent.mouseLocation
        var keyWindow: SelectionWindow?

        for item in captures {
            let win = SelectionWindow(
                contentRect: item.screen.frame,
                styleMask: [.borderless],
                backing: .buffered,
                defer: false
            )
            win.isOpaque = true
            win.hasShadow = false
            win.isReleasedWhenClosed = false
            win.backgroundColor = .black
            win.level = NSWindow.Level(rawValue: Int(CGShieldingWindowLevel()))
            win.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .stationary, .ignoresCycle]
            win.acceptsMouseMovedEvents = true
            win.setFrame(item.screen.frame, display: true)

            let view = FrozenSelectionView(
                frame: CGRect(origin: .zero, size: item.screen.frame.size),
                cgImage: item.cg,
                screenTopLeft: item.topLeft,
                topSafeInset: item.screen.safeAreaInsets.top,
                coordinator: self
            )
            win.contentView = view
            win.orderFrontRegardless()
            if item.screen.frame.contains(mouseGlobal) || keyWindow == nil {
                keyWindow = win
            }
            windows.append(win)
            views.append(view)
        }

        // 按下快捷键瞬间（无需移动鼠标）即按当前光标位置自动预选所在软件窗口
        updateHover(globalPoint: cocoaPointToTopLeft(mouseGlobal, primaryHeight: primaryHeight))

        app.activate(ignoringOtherApps: true)
        if let kw = keyWindow {
            kw.makeKeyAndOrderFront(nil)
            if let content = kw.contentView {
                kw.makeFirstResponder(content)
            }
        }
        NSCursor.crosshair.set()

        let launchedAt = Date()
        hasBecomeActive = app.isActive
        becomeActiveObserver = NotificationCenter.default.addObserver(
            forName: NSApplication.didBecomeActiveNotification,
            object: app,
            queue: .main
        ) { [weak self] _ in
            self?.hasBecomeActive = true
        }
        resignObserver = NotificationCenter.default.addObserver(
            forName: NSApplication.didResignActiveNotification,
            object: app,
            queue: .main
        ) { [weak self] _ in
            guard let self = self, !self.finished else { return }
            // 前 250ms 让 WindowServer 完成上一窗口失活与焦点交接；之后失活即刻退出冻屏
            if Date().timeIntervalSince(launchedAt) >= 0.25 {
                self.cancel()
            } else {
                self.focusStolenDuringStartup = true
            }
        }
        workspaceActivateObserver = NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didActivateApplicationNotification,
            object: nil,
            queue: .main
        ) { [weak self] note in
            guard let self = self, !self.finished else { return }
            guard let running = note.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication else { return }
            let otherPid = running.processIdentifier
            if otherPid == getpid() { return }
            let elapsed = Date().timeIntervalSince(launchedAt)
            if elapsed < 0.25 {
                // 宿主调用 main.hide() 后、在 sidecar 真正拿到前台之前的瞬间，WindowServer 会短暂激活
                // 原先的前台应用（priorFrontPid）或宿主本身（initialParentPid），不能误判成被抢焦点。
                // 但一旦本进程已激活过，任何外部应用激活都视为真实切换。
                if !self.hasBecomeActive && (otherPid == self.initialParentPid || otherPid == self.priorFrontPid) {
                    return
                }
                self.focusStolenDuringStartup = true
                return
            }
            self.cancel()
        }
        let retryWork = DispatchWorkItem { [weak self, weak keyWindow] in
            guard let self = self, !self.finished else { return }
            if !app.isActive && !self.focusStolenDuringStartup {
                app.activate(ignoringOtherApps: true)
                keyWindow?.makeKeyAndOrderFront(nil)
            }
        }
        retryActivateWork = retryWork
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.25, execute: retryWork)

        let verifyWork = DispatchWorkItem { [weak self] in
            guard let self = self, !self.finished else { return }
            // 两次 activate 共 500ms 后仍未拿到前台焦点（包括被抢焦点或系统静默拒绝激活，如安全键盘输入），
            // 主动退出冻屏，防止全屏遮罩收不到 Esc
            if !app.isActive {
                self.cancel()
            }
        }
        verifyActiveWork = verifyWork
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.50, execute: verifyWork)

        eventMonitor = NSEvent.addLocalMonitorForEvents(matching: [.mouseMoved, .keyDown, .rightMouseDown]) { [weak self] event in
            guard let self = self else { return nil }
            if event.type == .mouseMoved {
                if !self.views.contains(where: { $0.isCurrentlyDragging }) {
                    // 统一读取跨显示器全局鼠标坐标，避免 keyWindow 越界坐标被钳回主屏边缘
                    let globalPt = cocoaPointToTopLeft(NSEvent.mouseLocation, primaryHeight: self.primaryScreenHeight)
                    self.updateHover(globalPoint: globalPt)
                }
                return event
            }
            if event.type == .rightMouseDown {
                self.cancel()
                return nil
            }
            let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
            let isPeriod = event.charactersIgnoringModifiers == "." && flags.contains(.command)
            let isW = event.charactersIgnoringModifiers == "w" && flags.contains(.command)
            let isC = event.charactersIgnoringModifiers == "c" && flags.contains(.control)
            if event.keyCode == 53 || isPeriod || isW || isC {
                self.cancel()
                return nil
            }
            // 吞掉空格（49）及多余按键，不让系统发出提示音
            return nil
        }

        parentWatchdog = Timer.scheduledTimer(withTimeInterval: 1.0, repeats: true) { [weak self] _ in
            guard let self = self else { return }
            if getppid() == 1 || getppid() != self.initialParentPid {
                self.cancel()
            }
        }
        idleWatchdog = Timer.scheduledTimer(withTimeInterval: 115.0, repeats: false) { [weak self] _ in
            self?.cancel()
        }

        app.run()
        exit(0)
    }

    private func teardownWindows() {
        retryActivateWork?.cancel()
        retryActivateWork = nil
        verifyActiveWork?.cancel()
        verifyActiveWork = nil
        parentWatchdog?.invalidate()
        parentWatchdog = nil
        idleWatchdog?.invalidate()
        idleWatchdog = nil
        if let observer = becomeActiveObserver {
            NotificationCenter.default.removeObserver(observer)
            becomeActiveObserver = nil
        }
        if let observer = resignObserver {
            NotificationCenter.default.removeObserver(observer)
            resignObserver = nil
        }
        if let observer = workspaceActivateObserver {
            NSWorkspace.shared.notificationCenter.removeObserver(observer)
            workspaceActivateObserver = nil
        }
        if let monitor = eventMonitor {
            NSEvent.removeMonitor(monitor)
            eventMonitor = nil
        }
        for view in views {
            view.releaseImage()
        }
        views.removeAll()
        for win in windows {
            win.orderOut(nil)
            win.close()
        }
        windows.removeAll()
        NSCursor.arrow.set()
        NSApplication.shared.deactivate()
    }

    func cancel() {
        guard !finished else { return }
        finished = true
        teardownWindows()
        emitJsonLine(["event": "cancelled"])
        exit(0)
    }

    func complete(selection: CaptureSelection, screenImage: CGImage) {
        guard !finished else { return }
        // [R2-P1-1] 用紧致位图拷贝替代 screenImage.cropping(to:)，彻底消除 2K/4K 页对齐屏幕右底选区的 CoreImage SIGBUS
        guard let cropped = materializeCaptureCrop(screenImage, cropRect: selection.cropRect) else {
            FileHandle.standardError.write("选区裁剪失败\n".data(using: .utf8)!)
            finished = true
            teardownWindows()
            exit(2)
        }
        finished = true
        teardownWindows()
        // 第 1 行立刻写出选区坐标与真实缩放：Rust 随即释放热键锁并提前打开覆盖层
        emitJsonLine([
            "event": "selected",
            "x": selection.x,
            "y": selection.y,
            "w": selection.w,
            "h": selection.h,
            "scale": selection.scale,
            "bounds": selection.bounds,
        ])
        let ocrStarted = Date()
        let env = self.environment
        let captureOut = env["SENSE_OCR_CAPTURE_OUT"]
        // 回到 runloop 立即把 orderOut 刷新给 WindowServer，同时在后台并发跑 Vision 识别与 PNG 落盘，
        // 结果与 exit 切回主线程收尾，避免与 app.run() 并发退出
        DispatchQueue.global(qos: .userInitiated).async {
            let pngGroup = DispatchGroup()
            if let path = captureOut, !path.isEmpty {
                pngGroup.enter()
                DispatchQueue.global(qos: .userInitiated).async {
                    _ = writePNG(cgImage: cropped, to: URL(fileURLWithPath: path))
                    pngGroup.leave()
                }
            }
            let result = recognizeImage(cropped, startedAt: ocrStarted, environment: env)
            pngGroup.wait()
            DispatchQueue.main.async {
                switch result {
                case .success(let lines):
                    emitJsonLine(["event": "ocr", "lines": lines])
                    exit(0)
                case .failure(let err):
                    FileHandle.standardError.write("\(err.message)\n".data(using: .utf8)!)
                    exit(3)
                }
            }
        }
    }
}

func runCaptureMode(environment: [String: String]) -> Never {
    // 仅供 cargo test 免交互端到端验证两阶段协议与裁剪精度
    if let testPng = environment["SENSE_OCR_TEST_CAPTURE_PNG"], !testPng.isEmpty {
        if environment["SENSE_OCR_TEST_CAPTURE_CANCEL"] == "1" {
            emitJsonLine(["event": "cancelled"])
            exit(0)
        }
        guard let cg = loadCGImage(fromFile: testPng) else {
            FileHandle.standardError.write("读不到测试截图\n".data(using: .utf8)!)
            exit(2)
        }
        let scale = environment["SENSE_OCR_TEST_CAPTURE_SCALE"].flatMap(Double.init).flatMap { $0 > 0 ? $0 : nil } ?? 1.0
        let screenW = CGFloat(cg.width) / CGFloat(scale)
        let screenH = CGFloat(cg.height) / CGFloat(scale)
        let screenTopLeft = CGRect(x: 0, y: 0, width: screenW, height: screenH)
        let rectTuple: (CGFloat, CGFloat, CGFloat, CGFloat)?
        if let winJson = environment["SENSE_OCR_TEST_WINDOWS_JSON"],
           let clickRaw = environment["SENSE_OCR_TEST_CLICK_POINT"],
           let data = winJson.data(using: .utf8),
           let rawArr = (try? JSONSerialization.jsonObject(with: data)) as? [[String: Any]] {
            let clickParts = clickRaw.split(separator: ",").compactMap { Double($0.trimmingCharacters(in: .whitespaces)) }
            let cands = parseCandidateWindows(from: rawArr, excludingPIDs: [])
            if clickParts.count == 2,
               let pre = pickHoveredWindowRect(
                   globalPoint: CGPoint(x: clickParts[0], y: clickParts[1]),
                   candidates: cands,
                   screenTopLeft: screenTopLeft
               ),
               case .selectPreselected(let confirmed) = resolvePointerRelease(
                   start: CGPoint(x: clickParts[0], y: clickParts[1]),
                   end: CGPoint(x: clickParts[0], y: clickParts[1]),
                   exceededDragSlop: false,
                   lockedHoverRect: pre
               ) {
                rectTuple = (confirmed.origin.x, confirmed.origin.y, confirmed.size.width, confirmed.size.height)
            } else {
                rectTuple = nil
            }
        } else {
            let parts = (environment["SENSE_OCR_TEST_CAPTURE_RECT"] ?? "").split(separator: ",").compactMap { Double($0.trimmingCharacters(in: .whitespaces)) }
            rectTuple = parts.count == 4
                ? (CGFloat(parts[0]), CGFloat(parts[1]), CGFloat(parts[2]), CGFloat(parts[3]))
                : (0, 0, screenW, screenH)
        }
        guard let (rx, ry, rw, rh) = rectTuple,
              let sel = computeSelection(
            start: CGPoint(x: rx, y: ry),
            end: CGPoint(x: rx + rw, y: ry + rh),
            screenTopLeft: screenTopLeft,
            imageWidth: cg.width,
            imageHeight: cg.height
        ), let cropped = materializeCaptureCrop(cg, cropRect: sel.cropRect) else {
            emitJsonLine(["event": "cancelled"])
            exit(0)
        }
        if let captureOut = environment["SENSE_OCR_CAPTURE_OUT"], !captureOut.isEmpty {
            _ = writePNG(cgImage: cropped, to: URL(fileURLWithPath: captureOut))
        }
        emitJsonLine([
            "event": "selected",
            "x": sel.x,
            "y": sel.y,
            "w": sel.w,
            "h": sel.h,
            "scale": sel.scale,
            "bounds": sel.bounds,
        ])
        if let delayMs = environment["SENSE_OCR_TEST_CAPTURE_OCR_DELAY_MS"].flatMap(Double.init), delayMs > 0 {
            Thread.sleep(forTimeInterval: min(delayMs, 5000) / 1000.0)
        }
        switch recognizeImage(cropped, startedAt: Date(), environment: environment) {
        case .success(let lines):
            emitJsonLine(["event": "ocr", "lines": lines])
            exit(0)
        case .failure(let err):
            FileHandle.standardError.write("\(err.message)\n".data(using: .utf8)!)
            exit(3)
        }
    }

    let coordinator = CaptureCoordinator(environment: environment)
    coordinator.start()
}

func runSavePngMode(sourcePath: String, defaultName: String) -> Never {
    guard let data = try? Data(contentsOf: URL(fileURLWithPath: sourcePath)), !data.isEmpty else {
        FileHandle.standardError.write("读不到要保存的图片\n".data(using: .utf8)!)
        exit(2)
    }
    let app = NSApplication.shared
    app.setActivationPolicy(.accessory)
    app.activate(ignoringOtherApps: true)

    let panel = NSSavePanel()
    panel.allowedContentTypes = [.png]
    panel.canCreateDirectories = true
    panel.isExtensionHidden = false
    panel.title = "保存截图"
    let baseName = defaultName.trimmingCharacters(in: .whitespacesAndNewlines)
    let safeName = baseName.isEmpty ? "sense-capture.png" : (baseName.lowercased().hasSuffix(".png") ? baseName : "\(baseName).png")
    panel.nameFieldStringValue = safeName

    let result = panel.runModal()
    guard result == .OK, let destUrl = panel.url else {
        emitJsonLine(["saved": false])
        exit(0)
    }
    let finalUrl = destUrl.pathExtension.lowercased() == "png" ? destUrl : destUrl.appendingPathExtension("png")
    do {
        try data.write(to: finalUrl, options: .atomic)
        emitJsonLine(["saved": true, "path": finalUrl.path])
        exit(0)
    } catch {
        FileHandle.standardError.write("保存图片失败：\(error.localizedDescription)\n".data(using: .utf8)!)
        exit(2)
    }
}

final class PasteableSecureTextField: NSSecureTextField {
    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        if flags == .command, let chars = event.charactersIgnoringModifiers?.lowercased() {
            switch chars {
            case "v":
                if NSApp.sendAction(#selector(NSText.paste(_:)), to: nil, from: self) { return true }
            case "c":
                if NSApp.sendAction(#selector(NSText.copy(_:)), to: nil, from: self) { return true }
            case "x":
                if NSApp.sendAction(#selector(NSText.cut(_:)), to: nil, from: self) { return true }
            case "a":
                if NSApp.sendAction(#selector(NSResponder.selectAll(_:)), to: nil, from: self) { return true }
            case "z":
                if NSApp.sendAction(Selector(("undo:")), to: nil, from: self) { return true }
            default:
                break
            }
        } else if flags == [.command, .shift], event.charactersIgnoringModifiers?.lowercased() == "z" {
            if NSApp.sendAction(Selector(("redo:")), to: nil, from: self) { return true }
        }
        return super.performKeyEquivalent(with: event)
    }
}

func installPromptEditMenu(_ app: NSApplication) {
    let mainMenu = NSMenu()
    // 遵循 AppKit 标准菜单布局：0 号位放应用菜单占位，1 号位放 Edit 菜单
    mainMenu.addItem(NSMenuItem())
    let editItem = NSMenuItem()
    let editMenu = NSMenu(title: "Edit")
    editMenu.addItem(withTitle: "Undo", action: Selector(("undo:")), keyEquivalent: "z")
    editMenu.addItem(withTitle: "Redo", action: Selector(("redo:")), keyEquivalent: "Z")
    editMenu.addItem(NSMenuItem.separator())
    editMenu.addItem(withTitle: "Cut", action: #selector(NSText.cut(_:)), keyEquivalent: "x")
    editMenu.addItem(withTitle: "Copy", action: #selector(NSText.copy(_:)), keyEquivalent: "c")
    editMenu.addItem(withTitle: "Paste", action: #selector(NSText.paste(_:)), keyEquivalent: "v")
    editMenu.addItem(withTitle: "Select All", action: #selector(NSResponder.selectAll(_:)), keyEquivalent: "a")
    editItem.submenu = editMenu
    mainMenu.addItem(editItem)
    app.mainMenu = mainMenu
}

func promptKeyResultPayload(action: String, key: String?) -> [String: Any] {
    if let key = key {
        return ["action": action, "key": key]
    }
    return ["action": action]
}

func runPromptKeyMode(providerLabel: String, baseUrl: String, defaultMode: String) -> Never {
    let app = NSApplication.shared
    app.setActivationPolicy(.accessory)
    installPromptEditMenu(app)
    app.activate(ignoringOtherApps: true)

    let draftFirst = defaultMode == "draft"
    let label = providerLabel.trimmingCharacters(in: .whitespacesAndNewlines)
    let displayLabel = label.isEmpty ? "服务商" : label
    let displayUrl = baseUrl.trimmingCharacters(in: .whitespacesAndNewlines)

    var validationHint = ""
    while true {
        let alert = NSAlert()
        alert.alertStyle = .informational
        alert.messageText = "输入 \(displayLabel) API Key"
        var info = "将绑定至：\(displayUrl)\n密钥只在系统原生进程中处理并存入 macOS 钥匙串或本次临时测试内存，绝不进入网页界面。"
        if !validationHint.isEmpty {
            info += "\n\n\(validationHint)"
        }
        alert.informativeText = info

        let field = PasteableSecureTextField(frame: NSRect(x: 0, y: 0, width: 380, height: 24))
        field.placeholderString = "粘贴 API Key（支持 ⌘V）"
        field.bezelStyle = .roundedBezel
        alert.accessoryView = field
        alert.window.initialFirstResponder = field

        let cancelBtn: NSButton
        if draftFirst {
            alert.addButton(withTitle: "仅临时测试")
            alert.addButton(withTitle: "保存 Key")
            cancelBtn = alert.addButton(withTitle: "取消")
        } else {
            alert.addButton(withTitle: "保存 Key")
            alert.addButton(withTitle: "仅临时测试")
            cancelBtn = alert.addButton(withTitle: "取消")
        }
        cancelBtn.keyEquivalent = "\u{1b}"

        alert.layout()
        app.activate(ignoringOtherApps: true)
        alert.window.makeKeyAndOrderFront(nil)
        alert.window.makeFirstResponder(field)

        let response = alert.runModal()
        let chosen: String
        switch response {
        case .alertFirstButtonReturn:
            chosen = draftFirst ? "draft" : "save"
        case .alertSecondButtonReturn:
            chosen = draftFirst ? "save" : "draft"
        default:
            emitJsonLine(promptKeyResultPayload(action: "cancel", key: nil))
            exit(0)
        }

        let trimmed = field.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty {
            validationHint = "API Key 不能为空，请粘贴后重试或点击「取消」。"
            continue
        }
        if trimmed.utf8.contains(where: { $0 < 0x20 || $0 >= 0x7f }) {
            validationHint = "API Key 包含非法字符或换行，请重新粘贴后再试。"
            continue
        }
        emitJsonLine(promptKeyResultPayload(action: chosen, key: trimmed))
        exit(0)
    }
}

// MARK: - 入口

let args = CommandLine.arguments
if args.count >= 2 && args[1] == "--selftest" { runSelfTest() }
if args.count >= 2 && args[1] == "--capture" { runCaptureMode(environment: ProcessInfo.processInfo.environment) }
if args.count >= 4 && args[1] == "--save-png" { runSavePngMode(sourcePath: args[2], defaultName: args[3]) }
if args.count >= 2 && args[1] == "--prompt-key" {
    guard args.count >= 5 else {
        FileHandle.standardError.write("用法：sense-ocr --prompt-key <服务商名称> <Base URL> <save|draft>\n".data(using: .utf8)!)
        exit(2)
    }
    runPromptKeyMode(providerLabel: args[2], baseUrl: args[3], defaultMode: args[4])
}

/// 辅助程序启动的时刻：第三遍的期限从这里算起（Rust 那边的 60 秒也是从启动算起）
let processStarted = Date()

guard args.count >= 2,
      let cg = loadCGImage(fromFile: args[1])
else {
    FileHandle.standardError.write("读不到图片\n".data(using: .utf8)!)
    exit(2)
}

switch recognizeImage(cg, startedAt: processStarted, environment: ProcessInfo.processInfo.environment) {
case .success(let out):
    let data = try JSONSerialization.data(withJSONObject: out, options: [])
    FileHandle.standardOutput.write(data)
case .failure(let err):
    FileHandle.standardError.write("\(err.message)\n".data(using: .utf8)!)
    exit(3)
}
