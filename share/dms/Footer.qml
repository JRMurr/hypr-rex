import QtQuick
import qs.Common
import qs.DCommon.Widgets

// Below the sessions: the daemon's forwards, and the hosts it follows, which it can add and remove.
Column {
    id: footer

    // `rextile forwards --json`'s.
    property var forwards: []
    // `ls --json`'s: label and connected.
    property var hosts: []
    property bool expanded: false
    // Typing a new host.
    property bool adding: false
    // The label of the host being removed, once asked.
    property string removing: ""
    signal stopRequested(int local)
    signal browseRequested(int local)
    signal hostAdded(string label, var endpoints)
    signal hostRemoved(string label)

    readonly property int rowHeight: 32

    onExpandedChanged: {
        adding = false;
        removing = "";
    }

    component Header: StyledText {
        height: footer.rowHeight
        leftPadding: Theme.spacingS
        verticalAlignment: Text.AlignVCenter
        color: Theme.surfaceVariantText
        font.pixelSize: Theme.fontSizeSmall
        font.bold: true
        font.capitalization: Font.AllUppercase
    }

    component Line: Rectangle {
        id: line

        property alias text: label.text
        property color textColor: Theme.surfaceText
        default property alias buttons: actions.data
        signal clicked

        width: footer.width
        height: footer.rowHeight
        radius: Theme.cornerRadius
        color: mouse.containsMouse ? Theme.primaryHover : "transparent"

        MouseArea {
            id: mouse

            anchors.fill: parent
            hoverEnabled: true
            cursorShape: Qt.PointingHandCursor
            onClicked: line.clicked()
        }

        StyledText {
            id: label

            anchors {
                left: parent.left
                leftMargin: Theme.spacingS
                right: actions.left
                rightMargin: Theme.spacingS
                verticalCenter: parent.verticalCenter
            }
            textFormat: Text.PlainText
            elide: Text.ElideRight
            color: line.textColor
            font.pixelSize: Theme.fontSizeMedium
        }

        Row {
            id: actions

            anchors {
                right: parent.right
                rightMargin: Theme.spacingXS
                verticalCenter: parent.verticalCenter
            }
            spacing: Theme.spacingXS
        }
    }

    component Button: DActionButton {
        iconSize: Theme.iconSize - 4
        buttonSize: footer.rowHeight - 4
    }

    Header {
        visible: footer.forwards.length > 0
        text: "Forwards"
    }

    Repeater {
        model: footer.forwards

        Line {
            required property var modelData

            text: `localhost:${modelData.local}  →  ${modelData.port} on ${modelData.host}`
            onClicked: footer.browseRequested(modelData.local)

            Button {
                iconName: "close"
                onClicked: footer.stopRequested(modelData.local)
            }
        }
    }

    Line {
        text: `Hosts (${footer.hosts.length})`
        textColor: Theme.surfaceVariantText
        onClicked: footer.expanded = !footer.expanded

        DIcon {
            anchors.verticalCenter: parent.verticalCenter
            name: footer.expanded ? "expand_less" : "expand_more"
            size: Theme.iconSize
            color: Theme.surfaceVariantText
        }
    }

    Repeater {
        model: footer.expanded ? footer.hosts : []

        Line {
            required property var modelData
            readonly property bool asked: footer.removing === modelData.label

            text: asked ? `Remove “${modelData.label}”?` : `${modelData.label}  ·  ${modelData.connected ? "connected" : "away"}`
            textColor: asked ? Theme.error : modelData.connected ? Theme.surfaceText : Theme.surfaceVariantText

            Button {
                iconName: asked ? "check" : "delete"
                iconColor: asked ? Theme.error : Theme.surfaceVariantText
                onClicked: {
                    if (!asked)
                        return footer.removing = modelData.label;
                    footer.removing = "";
                    footer.hostRemoved(modelData.label);
                }
            }

            Button {
                visible: asked
                iconName: "undo"
                onClicked: footer.removing = ""
            }
        }
    }

    Line {
        visible: footer.expanded && !footer.adding
        text: "+ Add host"
        onClicked: footer.adding = true
    }

    Column {
        visible: footer.adding
        width: footer.width

        component Field: DTextField {
            width: footer.width
            height: footer.rowHeight
            topPadding: 0
            bottomPadding: 0
            hidePlaceholderOnFocus: false
            Keys.onEscapePressed: footer.adding = false
        }

        Field {
            id: label

            placeholderText: "Label, such as studio"
            onAccepted: addresses.forceActiveFocus()
        }

        Field {
            id: addresses

            placeholderText: "Addresses, such as studio.tail1234.ts.net"
            onAccepted: {
                const endpoints = text.split(/\s+/).filter(e => e !== "");
                if (label.text.trim() === "" || endpoints.length === 0)
                    return;
                footer.hostAdded(label.text.trim(), endpoints);
                footer.adding = false;
            }
        }

        onVisibleChanged: {
            if (!visible)
                return;
            label.text = "";
            addresses.text = "";
            label.forceActiveFocus();
        }
    }
}
