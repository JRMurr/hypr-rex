import QtQuick

// Three dots that light up in turn.
Row {
    id: dots

    required property color color

    readonly property int count: 3
    readonly property int dotSize: 5
    readonly property int step: 250
    readonly property real dimmed: 0.25
    property int lit: 0

    spacing: dotSize

    Timer {
        interval: dots.step
        repeat: true
        running: dots.visible
        onTriggered: dots.lit = (dots.lit + 1) % dots.count
    }

    Repeater {
        model: dots.count

        Rectangle {
            required property int index

            width: dots.dotSize
            height: dots.dotSize
            radius: dots.dotSize / 2
            color: dots.color
            opacity: index === dots.lit ? 1 : dots.dimmed

            Behavior on opacity {
                NumberAnimation {
                    duration: dots.step
                }
            }
        }
    }
}
