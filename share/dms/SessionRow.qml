import QtQuick
import qs.Common
import qs.DCommon.Widgets

// One of the overview's rows: a server's header, a session, or a tab.
Rectangle {
    id: row

    required property var entry
    // The colour for a notice's level.
    required property var levelColor
    // A folder of `<app>.png`; empty for none.
    required property string icons
    signal picked

    readonly property bool isTab: entry.kind === "tab"
    readonly property bool isHost: entry.kind === "host"
    readonly property bool hasTab: entry.target?.startsWith("window:") ?? false
    readonly property bool working: entry.notice?.level === "working"
    // A program names itself: only a plain name becomes a path.
    readonly property bool plainApp: /^[a-z0-9-]+$/.test(entry.app ?? "")
    readonly property int rowHeight: 32
    // Also without a message, so that rows stay put as messages come and go.
    readonly property int appRowHeight: 44
    readonly property int iconSize: 20
    readonly property real awayOpacity: 0.5

    height: entry.app ? appRowHeight : rowHeight
    radius: Theme.cornerRadius
    color: entry.shown ? Theme.primarySelected : mouse.containsMouse ? Theme.primaryHover : "transparent"
    opacity: entry.away ? awayOpacity : 1

    Item {
        id: icon

        anchors {
            left: parent.left
            leftMargin: Theme.spacingS + (row.isTab ? Theme.spacingL : 0)
            verticalCenter: parent.verticalCenter
        }
        visible: row.hasTab
        width: visible ? row.iconSize : 0
        height: row.iconSize

        Image {
            id: art

            anchors.fill: parent
            source: row.icons && row.plainApp ? `file://${row.icons}/${row.entry.app}.png` : ""
            mipmap: true
        }

        DIcon {
            anchors.centerIn: parent
            visible: art.status !== Image.Ready
            name: row.entry.app ? "smart_toy" : "terminal"
            size: row.iconSize
            color: Theme.surfaceVariantText
        }
    }

    StyledText {
        id: name

        anchors {
            left: icon.right
            leftMargin: row.hasTab ? Theme.spacingS : 0
            verticalCenter: parent.verticalCenter
            verticalCenterOffset: message.visible ? -message.height / 2 : 0
        }
        // A session's tab gets at least half the row.
        width: Math.min(implicitWidth, row.entry.detail ? row.width / 2 - x : notice.x - Theme.spacingS - x)
        text: row.entry.name ?? ""
        textFormat: Text.PlainText
        elide: Text.ElideRight
        wrapMode: Text.NoWrap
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
            verticalCenter: name.verticalCenter
        }
        text: row.entry.detail ?? ""
        textFormat: Text.PlainText
        elide: Text.ElideRight
        wrapMode: Text.NoWrap
        color: Theme.surfaceVariantText
        font.pixelSize: Theme.fontSizeMedium
    }

    StyledText {
        id: message

        anchors {
            left: name.left
            right: notice.left
            rightMargin: Theme.spacingS
            top: name.bottom
        }
        visible: text !== ""
        text: row.entry.message ?? ""
        textFormat: Text.PlainText
        elide: Text.ElideRight
        wrapMode: Text.NoWrap
        color: Theme.surfaceVariantText
        font.pixelSize: Theme.fontSizeSmall
    }

    WorkingDots {
        anchors {
            right: parent.right
            rightMargin: Theme.spacingS
            verticalCenter: parent.verticalCenter
        }
        visible: row.working
        color: row.levelColor("working")
    }

    StyledText {
        id: notice

        anchors {
            right: parent.right
            rightMargin: Theme.spacingS
            verticalCenter: parent.verticalCenter
        }
        // The dots say it; the word keeps their room.
        opacity: row.working ? 0 : 1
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
