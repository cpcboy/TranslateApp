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

/// 一张图的 RGB 像素（sRGB，每像素 4 字节，第 4 字节不用），第 0 行在最上面。
///
/// 一律先转进 sRGB 再读：截图带的是显示器的色彩空间（新 Mac 多半是 Display P3），
/// 把 P3 的数字当 sRGB 用，饱和的底色会发灰。交给 CoreGraphics 做色彩匹配，读到的就是网页里同一个颜色该写的值。
struct Raster {
    let width: Int
    let height: Int
    let bytes: [UInt8]

    init?(cgImage: CGImage) {
        let width = cgImage.width
        let height = cgImage.height
        // 像素数封顶：一张图要占 4 字节 × 像素数的内存，分配失败会让整个 OCR 进程崩掉。
        // 4000 万像素（8K × 5K）以内的屏幕截图都够用，更大的不做像素分析，使用方退回「只有文字和位置」的旧做法
        guard width > 0, height > 0, width <= 20_000, height <= 20_000, width * height <= 40_000_000,
              let space = CGColorSpace(name: CGColorSpace.sRGB) else { return nil }
        var buffer = [UInt8](repeating: 0, count: width * height * 4)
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
    for other in chineseFirst {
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

    if let blankRaster = makeImage(width: 1600, height: 1000, bg: (240, 240, 240), rects: []) {
        let trimmedBlank = trimMargins(blankRaster, in: PixelRect(x: 0, y: 0, w: 1600, h: 1000), pad: 32)
        check(trimmedBlank == PixelRect(x: 0, y: 0, w: 1600, h: 1000),
              "trimMargins：全纯色图应安全返回整图矩形，实际 \(trimmedBlank)")
    }

    // findVerticalGutter：双栏文本中间有 100px 空白栏缝（含 2px 横分隔线）必须切在栏缝中心，且 planOcrRegions 带 ±48px 重叠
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
        let split = findVerticalGutter(twoColRaster, in: PixelRect(x: 0, y: 0, w: 1800, h: 900))
        check(split != nil && split! >= 850 && split! <= 930,
              "findVerticalGutter：双栏空白缝应切在 850..930 内，实际 \(String(describing: split))")
        let twoColRegions = planOcrRegions(width: 1800, height: 900, raster: twoColRaster)
        let leftPane = twoColRegions.first(where: { !$0.cutsLeft && $0.cutsRight })
        let rightPane = twoColRegions.first(where: { $0.cutsLeft && !$0.cutsRight })
        check(leftPane != nil && rightPane != nil && (leftPane!.crop.right - rightPane!.crop.x) == bandedOcrGutterOverlapHalf * 2,
              "[P1-2] planOcrRegions：纵向分栏必须带 \(bandedOcrGutterOverlapHalf * 2)px 水平重叠防切字")
    } else {
        check(false, "无法构造双栏栏缝自检图")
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

    // planOcrRegions：小图单区；大屏有边框（不可裁边）时拆重叠横带且 <= 12 区
    let smallPlan = planOcrRegions(width: 1100, height: 780, raster: nil)
    check(smallPlan.count == 1 && smallPlan[0].crop == PixelRect(x: 0, y: 0, w: 1100, h: 780),
          "planOcrRegions：1280×820 以内必须走单区直出")
    let uhdPlan = planOcrRegions(width: 3840, height: 2160, raster: nil)
    check(uhdPlan.count >= 3 && uhdPlan.count <= bandedOcrMaxRegions,
          "planOcrRegions：4K 画面应拆分为 3..12 个重叠横带，实际 \(uhdPlan.count)")
    if uhdPlan.count >= 2 {
        let overlap = uhdPlan[0].crop.bottom - uhdPlan[1].crop.y
        check(overlap == bandedOcrOverlapHalf * 2 && !uhdPlan[0].cutsTop && uhdPlan[0].cutsBottom && uhdPlan[1].cutsTop,
              "planOcrRegions：相邻横带应重叠 \(bandedOcrOverlapHalf * 2)px 且切边标记准确，实际 overlap=\(overlap)")
    }

    // mergeRegionLines：丢弃贴内切边残片，优先保留完好版本并按重叠去重；[P1-3] 高置信短片段绝不能吞掉完整长行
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

    // 优先复用已确认的纯色顶/底边距锚色；若上下均无边距，则仅当边缘至少连续 2 列同色时才视作左右留白（绝不裁掉 1px 左/右边框或贴边笔画）
    let hasVertMargin = top > full.y || bottom < full.bottom - 1
    let leftAnchor = top > full.y ? topAnchor : (bottom < full.bottom - 1 ? botAnchor : raster.rgb(full.x, top))
    var left = full.x
    if hasVertMargin || (full.w >= 2 && colMatches(full.x, anchor: leftAnchor, top: top, bottom: bottom + 1) && colMatches(full.x + 1, anchor: leftAnchor, top: top, bottom: bottom + 1)) {
        while left < full.right && colMatches(left, anchor: leftAnchor, top: top, bottom: bottom + 1) { left += 1 }
    }
    if left >= full.right { return full }

    let rightAnchor = top > full.y
        ? raster.rgb(full.right - 1, full.y)
        : (bottom < full.bottom - 1 ? raster.rgb(full.right - 1, full.bottom - 1) : raster.rgb(full.right - 1, top))
    var right = full.right - 1
    if hasVertMargin || (full.w >= 2 && colMatches(full.right - 1, anchor: rightAnchor, top: top, bottom: bottom + 1) && colMatches(full.right - 2, anchor: rightAnchor, top: top, bottom: bottom + 1)) {
        while right > left && colMatches(right, anchor: rightAnchor, top: top, bottom: bottom + 1) { right -= 1 }
    }

    let x0 = max(full.x, left - pad)
    let y0 = max(full.y, top - pad)
    let x1 = min(full.right, right + 1 + pad)
    let y1 = min(full.bottom, bottom + 1 + pad)
    return PixelRect(x: x0, y: y0, w: max(1, x1 - x0), h: max(1, y1 - y0))
}

/// 纵向分栏切分的水平半重叠宽度（双侧共 96px 重叠，防止边界附近文字被切边残片过滤误删）。
let bandedOcrGutterOverlapHalf = 48

/// 在宽区域（> 1400px）中间 50% 寻找真正空白的纵向栏缝（宽度 >= 24px），绝不拦腰切穿任何正文、1× 细字或粗体实心笔画。
/// 每列先取众数背景色，检查整列相对背景色的偏离（连续偏离 >= 4px 或总偏离 > 1.5% 即非空白，仅放行 1–3px 水平细分隔线）；
/// 同时要求切分后左右两栏均存在真实非背景内容，避免把单栏页右侧大片留白误拆成空栏。
func findVerticalGutter(_ raster: Raster, in rect: PixelRect, minGutterWidth: Int = 24) -> Int? {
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
    let splitX = bestStart + bestLen / 2
    guard hasVisibleContent(x0: rect.x, x1: bestStart),
          hasVisibleContent(x0: bestStart + bestLen, x1: rect.right) else {
        return nil
    }
    return splitX
}

/// 规划 OCR 识别区域：小图单区直出；大图先裁纯色边距，再仅沿真实空白栏缝切分（最多 3 栏，带 ±48px 横向重叠），
/// 较高栏按重叠横带切分（上下各重叠 64px，共 128px），总区域数封顶 12 个。
func planOcrRegions(width: Int, height: Int, raster: Raster?) -> [OcrRegionSpec] {
    let full = PixelRect(x: 0, y: 0, w: width, h: height)
    guard width > 0, height > 0 else { return [] }
    if width <= bandedOcrMaxWidth && height <= bandedOcrMaxHeight {
        return [OcrRegionSpec(crop: full, owner: full, cutsTop: false, cutsBottom: false, cutsLeft: false, cutsRight: false)]
    }

    let content = raster.map { trimMargins($0, in: full, pad: 32) } ?? full
    if content.w <= bandedOcrMaxWidth && content.h <= bandedOcrMaxHeight {
        return [OcrRegionSpec(crop: content, owner: content, cutsTop: false, cutsBottom: false, cutsLeft: false, cutsRight: false)]
    }

    struct PaneSpec {
        let owner: PixelRect
        let cropX: Int
        let cropRight: Int
        let cutsLeft: Bool
        let cutsRight: Bool
    }

    // 仅沿真实空白栏缝拆分横向多栏（最多 3 栏），切分处各向邻栏延伸 ±48px 重叠，彻底避免单边切字
    var panes: [PaneSpec] = [
        PaneSpec(owner: content, cropX: content.x, cropRight: content.right, cutsLeft: false, cutsRight: false)
    ]
    if let raster = raster {
        while panes.count < 3 {
            guard let idx = panes.indices.max(by: { panes[$0].owner.w < panes[$1].owner.w }),
                  panes[idx].owner.w > 1400,
                  let splitX = findVerticalGutter(raster, in: panes[idx].owner) else { break }
            let target = panes[idx]
            let leftOwner = PixelRect(x: target.owner.x, y: target.owner.y, w: splitX - target.owner.x, h: target.owner.h)
            let rightOwner = PixelRect(x: splitX, y: target.owner.y, w: target.owner.right - splitX, h: target.owner.h)
            guard leftOwner.w >= 120, rightOwner.w >= 120 else { break }
            let leftCropRight = min(content.right, splitX + bandedOcrGutterOverlapHalf)
            let rightCropX = max(content.x, splitX - bandedOcrGutterOverlapHalf)
            panes.replaceSubrange(idx...idx, with: [
                PaneSpec(owner: leftOwner, cropX: target.cropX, cropRight: leftCropRight, cutsLeft: target.cutsLeft, cutsRight: true),
                PaneSpec(owner: rightOwner, cropX: rightCropX, cropRight: target.cropRight, cutsLeft: true, cutsRight: target.cutsRight),
            ])
        }
    }

    let maxRowsPerPane = max(1, min(5, bandedOcrMaxRegions / max(1, panes.count)))
    var regions: [OcrRegionSpec] = []
    for pane in panes {
        let r = pane.owner
        let cx = pane.cropX
        let cw = max(1, pane.cropRight - pane.cropX)
        if r.h <= bandedOcrMaxHeight || maxRowsPerPane == 1 {
            regions.append(OcrRegionSpec(
                crop: PixelRect(x: cx, y: r.y, w: cw, h: r.h),
                owner: r,
                cutsTop: false, cutsBottom: false,
                cutsLeft: pane.cutsLeft, cutsRight: pane.cutsRight
            ))
            continue
        }
        let targetH = cw > 2400 ? 540 : 640
        let rows = min(maxRowsPerPane, max(2, Int(ceil(Double(r.h) / Double(targetH)))))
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

/// 合并多区域识别结果：丢弃被内部切边拦腰截断的残片，优先保留远离切边、达到可靠置信档(>=0.5)、跨度完整、精细置信高、归属本区的版本，并按重叠去重。
/// 所有排序键均按单元素离散桶化后做严格字典序比较，保证严格弱序（Strict Weak Ordering），且避免高置信短片段吞掉完整长行。
func mergeRegionLines(_ candidates: [RegionCandidate]) -> [OcrCandidateLine] {
    let filtered = candidates.filter { !($0.interiorMargin < 3.0 && $0.line.h < 80.0) }
    func rankKey(_ item: RegionCandidate) -> (Int, Int, Int, Int, Int) {
        let safe = item.interiorMargin >= 16.0 ? 1 : 0
        let strongConf = item.line.confidence >= 0.5 ? 1 : 0
        let widthBucket = Int((item.line.w / 8.0).rounded())
        let confBucket = Int((item.line.confidence * 20.0).rounded())
        let owner = item.isOwner ? 1 : 0
        return (safe, strongConf, widthBucket, confBucket, owner)
    }
    let sorted = filtered.sorted { lhs, rhs in
        let lk = rankKey(lhs)
        let rk = rankKey(rhs)
        if lk != rk { return lk > rk }
        return readingOrderBefore(lhs.line, rhs.line)
    }
    var kept: [OcrCandidateLine] = []
    kept.reserveCapacity(sorted.count)
    for item in sorted {
        if !kept.contains(where: { linesOverlap($0, item.line, threshold: 0.45) }) {
            kept.append(item.line)
        }
    }
    kept.sort(by: readingOrderBefore)
    return kept
}

/// 阶段二漏检探测：在像素图里扫描未被任何已识别行覆盖的高对比度横向文字笔画集群（如 Vision 偶发漏掉的整行正文）。
/// 采用线性扫描活跃表 + 排序单趟合并（避免最坏 O(N³)）并优先返回条状正文集群而非大型方形配图，最多返回 6 个集群。
func findUncoveredTextClusters(_ raster: Raster, covered: [PixelRect], maxClusters: Int = 6) -> [PixelRect] {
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

    let stepY = H > 1200 ? 2 : 1
    let maxTotalClusters = 512
    var active: [Cluster] = []
    var finished: [Cluster] = []
    var rowSpans: [(Int, Int)] = []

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
        } else if active.count + finished.count < maxTotalClusters {
            active.append(Cluster(x0: x0, y0: y, x1: x1, y1: y, rowHits: 1, maxSegW: segW))
        }
    }

    var y = 1
    while y < H - 1 {
        // 离开 16px 竖向合并窗口的集群立即归档，保持活跃表极小
        if !active.isEmpty {
            var keptActive: [Cluster] = []
            keptActive.reserveCapacity(active.count)
            for c in active {
                if y - c.y1 > 16 {
                    finished.append(c)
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

        // 仅在未覆盖 x 区间内扫描横向笔画跳变（diff > 36）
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
                    if colorDistance(cur, prev) > 36 {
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

    finished.append(contentsOf: active)
    guard !finished.isEmpty else { return [] }

    let minHits = stepY == 1 ? 3 : 2
    let valid: [(rect: PixelRect, textLike: Bool)] = finished.compactMap { c in
        let cw = c.x1 - c.x0 + 1
        let ch = c.y1 - c.y0 + 1
        guard ch >= 6, cw >= 28, c.rowHits >= minHits else { return nil }
        // 拒绝大型接近方形的高纹理配图/缩略图块，防止挤占正文补救名额
        let aspect = Double(cw) / Double(ch)
        if cw > 220 && ch > 220 && aspect < 1.35 { return nil }
        // 单行形态应宽于高，避免孤立方形图标触发无谓重扫
        guard cw >= 48 || c.maxSegW >= Int(Double(ch) * 1.2) else { return nil }
        let isTextBand = aspect >= 1.5 || ch <= 120
        return (PixelRect(x: c.x0, y: c.y0, w: cw, h: ch), isTextBand)
    }

    // 条状正文集群严格排在方形图形之前，同档内优先宽度更大者
    let ranked = valid.sorted { lhs, rhs in
        if lhs.textLike != rhs.textLike { return lhs.textLike }
        if lhs.rect.w != rhs.rect.w { return lhs.rect.w > rhs.rect.w }
        return (lhs.rect.w * lhs.rect.h) > (rhs.rect.w * rhs.rect.h)
    }
    return Array(ranked.prefix(maxClusters).map(\.rect))
}

/// 将小裁剪图放大整数倍（如 2×），仅用于阶段二小字补救，提升 Vision 对小字号行的召回。
/// 先铺白底再绘制，保证透明底黑字 PNG 放大后不会因零填充成纯黑底而被吞掉笔画。
func upscaleCGImage(_ cg: CGImage, scale: Int) -> CGImage? {
    guard scale >= 2 else { return cg }
    let w = cg.width * scale
    let h = cg.height * scale
    guard w > 0, h > 0, w <= 6000, h <= 6000,
          let space = CGColorSpace(name: CGColorSpace.sRGB),
          let ctx = CGContext(
              data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: 0, space: space,
              bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue
          ) else { return nil }
    ctx.setFillColor(red: 1, green: 1, blue: 1, alpha: 1)
    ctx.fill(CGRect(x: 0, y: 0, width: w, height: h))
    ctx.interpolationQuality = .high
    ctx.draw(cg, in: CGRect(x: 0, y: 0, width: w, height: h))
    return ctx.makeImage()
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
private func runVisionPass(
    cg: CGImage,
    regions: [OcrRegionSpec],
    languages: [String],
    automatic: Bool,
    semaphore: DispatchSemaphore,
    cancelFlag: AtomicCancelFlag? = nil
) -> Result<(usable: [OcrCandidateLine], all: [OcrCandidateLine], firstError: Error?), Error> {
    let fullW = Double(cg.width)
    let fullH = Double(cg.height)
    guard !regions.isEmpty else { return .success(([], [], nil)) }

    // 单区且等于整图：直接跑原图，保持与旧路径逐字段、逐顺序一致
    if regions.count == 1 {
        let region = regions[0]
        let isFull = region.crop.x == 0 && region.crop.y == 0 && region.crop.w == cg.width && region.crop.h == cg.height
        let subCG: CGImage
        if isFull {
            subCG = cg
        } else if let cropped = cg.cropping(to: CGRect(x: region.crop.x, y: region.crop.y, width: region.crop.w, height: region.crop.h)) {
            subCG = cropped
        } else {
            return .failure(OcrFailure(message: "子区域裁剪失败"))
        }
        semaphore.wait()
        defer { semaphore.signal() }
        if cancelFlag?.isCancelled == true { return .failure(OcrFailure(message: "识别已取消")) }
        let req = makeTextRequest(languages: languages, automatic: automatic)
        let handler = VNImageRequestHandler(cgImage: subCG, options: [:])
        do {
            try handler.perform([req])
            let all = extractCandidateLines(from: req, crop: region.crop, fullWidth: fullW, fullHeight: fullH, minConfidence: 0.0)
            let usable = all.filter { $0.confidence >= 0.3 }
            return .success((usable, all, nil))
        } catch {
            return .failure(error)
        }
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
    let queue = DispatchQueue.global(qos: .userInitiated)

    for region in regions {
        group.enter()
        queue.async {
            defer { group.leave() }
            semaphore.wait()
            defer { semaphore.signal() }
            if cancelFlag?.isCancelled == true { return }
            let cropCGRect = CGRect(x: region.crop.x, y: region.crop.y, width: region.crop.w, height: region.crop.h)
            guard let subCG = cg.cropping(to: cropCGRect) else { return }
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
    let mergedUsable = mergeRegionLines(collector.usableCandidates)
    let mergedAll = mergeRegionLines(collector.allCandidates)
    return .success((mergedUsable, mergedAll, collector.firstErr))
}

@inline(__always)
private func clampPixel(_ value: Double) -> Int {
    Int(max(-1e7, min(1e7, value)))
}

/// 阶段二漏检补救：仅使用已选定的识别语言，对像素扫描发现的未覆盖文字集群做定向裁剪识别，并严格过滤重叠与低质量噪点。
private func rescueMissedLines(
    cg: CGImage,
    raster: Raster,
    existing: [OcrCandidateLine],
    languages: [String],
    automatic: Bool,
    chosenIsEnglishOnly: Bool,
    startedAt: Date
) -> [OcrCandidateLine] {
    guard Date().timeIntervalSince(startedAt) < 15.0 else { return [] }
    let fullW = Double(cg.width)
    let fullH = Double(cg.height)
    let covered = existing.map { line in
        PixelRect(
            x: clampPixel(line.x.rounded(.down)),
            y: clampPixel(line.y.rounded(.down)),
            w: max(1, clampPixel(line.w.rounded(.up))),
            h: max(1, clampPixel(line.h.rounded(.up)))
        )
    }
    let clusters = findUncoveredTextClusters(raster, covered: covered, maxClusters: 6)
    guard !clusters.isEmpty else { return [] }

    var rescued: [OcrCandidateLine] = []
    for cluster in clusters {
        if Date().timeIntervalSince(startedAt) >= 20.0 { break }
        guard let crop = raster.clip(PixelRect(
            x: cluster.x - 28, y: cluster.y - 18,
            w: cluster.w + 56, h: cluster.h + 36
        )) else { continue }
        guard let rawSub = cg.cropping(to: CGRect(x: crop.x, y: crop.y, width: crop.w, height: crop.h)) else { continue }
        let shouldUpscale = crop.h < 140 && crop.w <= 2800
        let inputCG = shouldUpscale ? (upscaleCGImage(rawSub, scale: 2) ?? rawSub) : rawSub

        let req = makeTextRequest(languages: languages, automatic: automatic)
        let handler = VNImageRequestHandler(cgImage: inputCG, options: [:])
        guard (try? handler.perform([req])) != nil else { continue }

        let found = extractCandidateLines(from: req, crop: crop, fullWidth: fullW, fullHeight: fullH, minConfidence: 0.3)
        let regionSpec = OcrRegionSpec(
            crop: crop, owner: crop,
            cutsTop: crop.y > 0, cutsBottom: crop.bottom < cg.height,
            cutsLeft: crop.x > 0, cutsRight: crop.right < cg.width
        )
        for line in found {
            // 丢弃紧贴裁剪内边缘被截断的残片
            if regionInteriorMargin(line, in: regionSpec) < 2.0 && line.h < 80.0 { continue }
            // 不能与已有行或刚补救出的行重叠
            if existing.contains(where: { linesOverlap($0, line, threshold: 0.35) }) { continue }
            if rescued.contains(where: { linesOverlap($0, line, threshold: 0.35) }) { continue }
            // 质量门槛：拒绝图标符号噪点与整行方框字
            if isAllBoxLike(line.text) { continue }
            if chosenIsEnglishOnly && hasChineseRun(line.text) { continue }
            let counts = letterCounts(line.text)
            let strongEnough = (line.confidence >= 0.5 && counts.all >= 2) || (line.confidence >= 0.3 && counts.all >= 4)
            guard strongEnough else { continue }
            rescued.append(line)
        }
    }
    return rescued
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
    let semaphore = DispatchSemaphore(value: 4)
    let regions: [OcrRegionSpec]
    let firstPassStarted = Date()

    if needsLargePartition {
        // 大图先构建一次 Raster（<15ms），供内容感知分带、漏检扫描与最终样式分析全程共用
        let preRaster = Raster(cgImage: cg)
        state.raster = preRaster
        regions = planOcrRegions(width: cg.width, height: cg.height, raster: preRaster)

        let group = DispatchGroup()
        let queue = DispatchQueue.global(qos: .userInitiated)
        group.enter()
        queue.async {
            defer { group.leave() }
            switch runVisionPass(cg: cg, regions: regions, languages: ["zh-Hans", "en-US"], automatic: false, semaphore: semaphore) {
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
            switch runVisionPass(cg: cg, regions: regions, languages: ["en-US", "zh-Hans"], automatic: false, semaphore: semaphore) {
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
        let full = PixelRect(x: 0, y: 0, w: cg.width, h: cg.height)
        regions = [OcrRegionSpec(crop: full, owner: full, cutsTop: false, cutsBottom: false, cutsLeft: false, cutsRight: false)]
        let fullW = Double(cg.width)
        let fullH = Double(cg.height)
        DispatchQueue.concurrentPerform(iterations: canPreflightAutomatic ? 4 : 3) { idx in
            let localHandler = VNImageRequestHandler(cgImage: cg, options: [:])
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
                let r = Raster(cgImage: cg)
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
        let detectHandler = VNImageRequestHandler(cgImage: cg, options: [:])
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
                let autoSem = DispatchSemaphore(value: 4)
                if case .success(let res) = runVisionPass(cg: cg, regions: regions, languages: ["en-US", "zh-Hans"], automatic: true, semaphore: autoSem, cancelFlag: cancelFlag) {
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

    // 阶段二漏检补救：仅用已选定语言补查未覆盖文字区，避免单行偶发漏检
    var rescuedCount = 0
    if let raster = raster {
        let rescueLanguages = (!usedAutomatic && chosenIsChinese) ? ["zh-Hans", "en-US"] : ["en-US", "zh-Hans"]
        let rescued = rescueMissedLines(
            cg: cg,
            raster: raster,
            existing: chosen,
            languages: rescueLanguages,
            automatic: usedAutomatic,
            chosenIsEnglishOnly: !usedAutomatic && !chosenIsChinese,
            startedAt: startedAt
        )
        if !rescued.isEmpty {
            rescuedCount = rescued.count
            chosen.append(contentsOf: rescued)
            chosen.sort(by: readingOrderBefore)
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
        guard let cropped = screenImage.cropping(to: selection.cropRect) else {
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
        ), let cropped = cg.cropping(to: sel.cropRect) else {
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

// MARK: - 入口

let args = CommandLine.arguments
if args.count >= 2 && args[1] == "--selftest" { runSelfTest() }
if args.count >= 2 && args[1] == "--capture" { runCaptureMode(environment: ProcessInfo.processInfo.environment) }
if args.count >= 4 && args[1] == "--save-png" { runSavePngMode(sourcePath: args[2], defaultName: args[3]) }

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
