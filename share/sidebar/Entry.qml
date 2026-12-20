import QtQuick

// A session, or one of its tabs with its status.
Rectangle {
    id: row

    required property Theme theme
    required property var entry
    signal picked

    readonly property bool isTab: entry.kind === "tab"

    height: isTab ? theme.tabHeight : theme.sessionHeight
    radius: theme.radius
    color: entry.shown ? theme.shown : mouse.containsMouse ? theme.hovered : "transparent"
    // Rows of a disconnected server fade.
    opacity: entry.away ? theme.awayOpacity : 1

    Text {
        anchors {
            left: parent.left
            leftMargin: row.theme.padding + (row.isTab ? row.theme.indent : 0)
            right: status.left
            rightMargin: status.text ? row.theme.padding : 0
            verticalCenter: parent.verticalCenter
        }
        text: row.entry.name ?? ""
        textFormat: Text.PlainText
        elide: Text.ElideRight
        color: row.theme.text
        font.pixelSize: row.theme.fontSize
        font.bold: !row.isTab
    }

    Text {
        id: status

        anchors {
            right: parent.right
            rightMargin: row.theme.padding
            verticalCenter: parent.verticalCenter
        }
        text: row.entry.status?.word ?? ""
        textFormat: Text.PlainText
        color: row.theme[row.entry.status?.color ?? "dim"]
        font.pixelSize: row.theme.statusFontSize
    }

    MouseArea {
        id: mouse

        anchors.fill: parent
        hoverEnabled: true
        onClicked: row.picked()
    }
}
