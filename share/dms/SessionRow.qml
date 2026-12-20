import QtQuick
import qs.Common
import qs.DCommon.Widgets

// One of the overview's rows: a server's header, a session, or a tab.
Rectangle {
    id: row

    required property var entry
    // The colour for a notice's level.
    required property var levelColor
    signal picked

    readonly property bool isTab: entry.kind === "tab"
    readonly property bool isHost: entry.kind === "host"
    readonly property int rowHeight: 32
    readonly property real awayOpacity: 0.5

    height: rowHeight
    radius: Theme.cornerRadius
    color: entry.shown ? Theme.primarySelected : mouse.containsMouse ? Theme.primaryHover : "transparent"
    opacity: entry.away ? awayOpacity : 1

    StyledText {
        id: name

        anchors {
            left: parent.left
            leftMargin: Theme.spacingS + (row.isTab ? Theme.spacingL : 0)
            verticalCenter: parent.verticalCenter
        }
        // A session's tab gets at least half the row.
        width: Math.min(implicitWidth, row.entry.detail ? row.width / 2 - x : notice.x - Theme.spacingS - x)
        text: row.entry.name ?? ""
        textFormat: Text.PlainText
        elide: Text.ElideRight
        color: row.isHost ? Theme.surfaceVariantText : Theme.surfaceText
        font.pixelSize: row.isHost ? Theme.fontSizeSmall : Theme.fontSizeMedium
        font.bold: !row.isTab
        font.capitalization: row.isHost ? Font.AllUppercase : Font.MixedCase
    }

    StyledText {
        anchors {
            left: name.right
            leftMargin: Theme.spacingS
            right: notice.left
            rightMargin: Theme.spacingS
            verticalCenter: parent.verticalCenter
        }
        text: row.entry.detail ?? ""
        textFormat: Text.PlainText
        elide: Text.ElideRight
        color: Theme.surfaceVariantText
        font.pixelSize: Theme.fontSizeMedium
    }

    StyledText {
        id: notice

        anchors {
            right: parent.right
            rightMargin: Theme.spacingS
            verticalCenter: parent.verticalCenter
        }
        text: row.entry.notice?.text ?? ""
        textFormat: Text.PlainText
        color: row.levelColor(row.entry.notice?.level)
        font.pixelSize: Theme.fontSizeSmall
    }

    MouseArea {
        id: mouse

        anchors.fill: parent
        // A host's header shows nothing.
        enabled: !!row.entry.target
        hoverEnabled: true
        cursorShape: Qt.PointingHandCursor
        onClicked: row.picked()
    }
}
