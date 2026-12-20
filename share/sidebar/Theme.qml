import QtQuick

// How the sidebar looks.
QtObject {
    readonly property int width: 260
    // Wide enough to rest the pointer on when another monitor lies past the edge.
    readonly property int edgeWidth: 6

    readonly property int padding: 8
    readonly property int indent: 14
    readonly property int sessionHeight: 30
    readonly property int tabHeight: 26
    readonly property int hostHeight: 24
    readonly property int radius: 6

    readonly property int fontSize: 13
    readonly property int statusFontSize: 11
    readonly property real awayOpacity: 0.5

    // How long the pointer rests on the edge before the hidden sidebar peeks out, and how long
    // it may stray before the sidebar hides again.
    readonly property int peekDelay: 250
    readonly property int hideDelay: 400

    readonly property color background: "#1e1e2e"
    readonly property color hovered: "#313244"
    readonly property color shown: "#45475a"
    readonly property color text: "#cdd6f4"
    readonly property color dim: "#7f849c"
    readonly property color needsUser: "#f9e2af"
    readonly property color error: "#f38ba8"
    readonly property color working: "#89b4fa"
    readonly property color done: "#a6e3a1"
}
