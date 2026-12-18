import SwiftUI

struct SideNotchShape: Shape {
    var edge: NotchEdge = .right
    var curlRadius: CGFloat
    var cornerRadius: CGFloat

    func path(in rect: CGRect) -> Path {
        let depth = edge.isVertical ? rect.width : rect.height
        let length = edge.isVertical ? rect.height : rect.width
        let canonical = canonicalPath(in: CGRect(x: 0, y: 0, width: depth, height: length))

        return
            canonical
            .applying(Self.transform(for: edge, depth: depth))
            .applying(CGAffineTransform(translationX: rect.minX, y: rect.minY))
    }

    static func transform(for edge: NotchEdge, depth: CGFloat) -> CGAffineTransform {
        switch edge {
        case .right:
            .identity
        case .left:
            CGAffineTransform(a: -1, b: 0, c: 0, d: 1, tx: depth, ty: 0)
        case .top:
            CGAffineTransform(a: 0, b: -1, c: 1, d: 0, tx: 0, ty: depth)
        }
    }

    private func canonicalPath(in rect: CGRect) -> Path {
        let wanted = max(0, min(cornerRadius, rect.width / 2))
        let curl = max(0, min(curlRadius, rect.height / 2, rect.width - wanted))
        let corner = max(0, min(wanted, (rect.height - 2 * curl) / 2))
        let bodyTop = rect.minY + curl
        let bodyBottom = rect.maxY - curl

        var path = Path()
        path.move(to: CGPoint(x: rect.maxX, y: rect.minY))
        if curl > 0 {
            path.addArc(
                center: CGPoint(x: rect.maxX - curl, y: rect.minY), radius: curl,
                startAngle: .degrees(0), endAngle: .degrees(90), clockwise: false)
        }
        path.addLine(to: CGPoint(x: rect.minX + corner, y: bodyTop))
        path.addArc(
            center: CGPoint(x: rect.minX + corner, y: bodyTop + corner), radius: corner,
            startAngle: .degrees(270), endAngle: .degrees(180), clockwise: true)
        path.addLine(to: CGPoint(x: rect.minX, y: bodyBottom - corner))
        path.addArc(
            center: CGPoint(x: rect.minX + corner, y: bodyBottom - corner), radius: corner,
            startAngle: .degrees(180), endAngle: .degrees(90), clockwise: true)
        path.addLine(to: CGPoint(x: rect.maxX - curl, y: bodyBottom))
        if curl > 0 {
            path.addArc(
                center: CGPoint(x: rect.maxX - curl, y: rect.maxY), radius: curl,
                startAngle: .degrees(270), endAngle: .degrees(360), clockwise: false)
        }
        path.closeSubpath()
        return path
    }
}

struct CardTailShape: Shape {
    var radius: CGFloat
    var tailLength: CGFloat
    var tailHeight: CGFloat
    var tipRadius: CGFloat = 0
    var baseFillet: CGFloat = 0
    var tail: Side = .trailing

    enum Side { case leading, trailing, top }

    func path(in rect: CGRect) -> Path {
        switch tail {
        case .trailing:
            return outline(in: rect)
        case .leading:
            return outline(in: rect).applying(CGAffineTransform(a: -1, b: 0, c: 0, d: 1, tx: 2 * rect.midX, ty: 0))
        case .top:
            let turned = outline(in: CGRect(x: 0, y: 0, width: rect.height, height: rect.width))
            return turned.applying(CGAffineTransform(a: 0, b: -1, c: 1, d: 0, tx: rect.minX, ty: rect.minY + rect.height))
        }
    }

    private func outline(in rect: CGRect) -> Path {
        let body = CGRect(x: rect.minX, y: rect.minY, width: rect.width - tailLength, height: rect.height)
        let r = max(0, min(radius, body.width / 2, body.height / 2))
        let half = max(0, min(tailHeight / 2, body.height / 2 - r))
        let tip = max(0, min(tipRadius, tailLength / 3))
        let fillet = max(0, min(baseFillet, half))
        let midY = rect.midY
        let baseTop = CGPoint(x: body.maxX, y: midY - half)
        let baseBottom = CGPoint(x: body.maxX, y: midY + half)
        let point = CGPoint(x: rect.maxX, y: midY)

        let p = CGMutablePath()
        p.move(to: CGPoint(x: body.minX + r, y: body.minY))
        p.addArc(tangent1End: CGPoint(x: body.maxX, y: body.minY), tangent2End: baseTop, radius: r)
        p.addArc(tangent1End: baseTop, tangent2End: point, radius: fillet)
        p.addArc(tangent1End: point, tangent2End: baseBottom, radius: tip)
        p.addArc(tangent1End: baseBottom, tangent2End: CGPoint(x: body.maxX, y: body.maxY), radius: fillet)
        p.addArc(tangent1End: CGPoint(x: body.maxX, y: body.maxY), tangent2End: CGPoint(x: body.minX, y: body.maxY), radius: r)
        p.addArc(tangent1End: CGPoint(x: body.minX, y: body.maxY), tangent2End: CGPoint(x: body.minX, y: body.minY), radius: r)
        p.addArc(tangent1End: CGPoint(x: body.minX, y: body.minY), tangent2End: CGPoint(x: body.maxX, y: body.minY), radius: r)
        p.closeSubpath()
        return Path(p)
    }
}
