// A DankMaterialShell bar widget: the shown Rex tab and how many others want something. Its
// popout lists every session. `rextile watch` decides what to show; this only draws it.
import QtQuick
import Quickshell
import Quickshell.Io
import Quickshell.Wayland
import qs.Common
import qs.DCommon.Widgets
import qs.Modules.Plugins

PluginComponent {
    id: root

    // The package puts its own rextile here.
    readonly property string bin: "rextile"
    readonly property int restartDelay: 2000
    readonly property int maxLabelWidth: 280
    // The popout's share of the screen's height before it scrolls.
    readonly property real maxListShare: 0.7
    readonly property real offlineOpacity: 0.5

    // DMS's window for the list, once it has opened.
    property var popout: null

    property var overview: null
    readonly property bool online: overview !== null
    readonly property var counts: overview?.counts ?? ({})
    readonly property string label: {
        const current = overview?.current;
        if (!current)
            return "";
        return current.tab ? `${current.session} › ${current.tab}` : current.session;
    }
    // Levels worth a count, most urgent first.
    readonly property var badges: [
        {
            level: "needs_user",
            mark: "!"
        },
        {
            level: "error",
            mark: "×"
        },
        {
            level: "working",
            mark: "●"
        },
        {
            level: "done",
            mark: "✓"
        }
    ].filter(badge => counts[badge.level] > 0)

    function levelColor(level) {
        switch (level) {
        case "needs_user":
            return Theme.warning;
        case "error":
            return Theme.error;
        case "working":
            return Theme.info;
        case "done":
            return Theme.success;
        default:
            return Theme.surfaceVariantText;
        }
    }

    function show(target) {
        Quickshell.execDetached([root.bin, "show", target]);
        root.closePopout();
    }

    // A click on a popout that hovering opened keeps it, instead of closing it.
    pillClickAction: popout?.shouldBeVisible && popout.hoverDismissEnabled ? () => popout.hoverDismissEnabled = false : null

    layerNamespacePlugin: "rextile"
    popoutWidth: 460

    // The daemon's state, a line at each change. It ends with the daemon.
    Process {
        id: watch

        command: [root.bin, "watch"]
        running: true
        stdout: SplitParser {
            onRead: line => root.overview = JSON.parse(line).overview
        }
        onRunningChanged: {
            if (running)
                return;
            root.overview = null;
            restart.start();
        }
    }

    Timer {
        id: restart

        interval: root.restartDelay
        onTriggered: watch.running = true
    }

    component Badges: Repeater {
        model: root.badges

        StyledText {
            required property var modelData

            text: root.counts[modelData.level] + modelData.mark
            color: root.levelColor(modelData.level)
            font.pixelSize: root.textSize
        }
    }

    component PillIcon: DIcon {
        name: "terminal"
        size: root.iconSize
        color: root.counts.needs_user > 0 ? Theme.warning : Theme.widgetIconColor
    }

    horizontalBarPill: Component {
        Row {
            spacing: Theme.spacingS
            opacity: root.online ? 1 : root.offlineOpacity

            PillIcon {
                anchors.verticalCenter: parent.verticalCenter
            }

            StyledText {
                anchors.verticalCenter: parent.verticalCenter
                visible: text !== ""
                width: Math.min(implicitWidth, root.maxLabelWidth)
                text: root.label
                textFormat: Text.PlainText
                elide: Text.ElideRight
                color: root.counts.needs_user > 0 ? Theme.warning : Theme.widgetTextColor
                font.pixelSize: root.textSize
            }

            Row {
                anchors.verticalCenter: parent.verticalCenter
                visible: root.badges.length > 0
                spacing: Theme.spacingXS

                Badges {}
            }
        }
    }

    verticalBarPill: Component {
        Column {
            spacing: Theme.spacingXS
            opacity: root.online ? 1 : root.offlineOpacity

            PillIcon {}

            Badges {}
        }
    }

    popoutContent: Component {
        PopoutComponent {
            // With the keyboard, closing would refocus the window from before, which hides the
            // tab just shown: it is on a special workspace.
            onParentPopoutChanged: {
                root.popout = parentPopout;
                if (parentPopout)
                    parentPopout.customKeyboardFocus = WlrKeyboardFocus.None;
            }

            Flickable {
                width: parent.width
                height: Math.min(list.height, (root.parentScreen?.height ?? Infinity) * root.maxListShare)
                contentHeight: list.height
                clip: true
                boundsBehavior: Flickable.StopAtBounds

                Column {
                    id: list

                    width: parent.width

                    StyledText {
                        visible: !root.online
                        text: "rextile daemon offline"
                        color: Theme.surfaceVariantText
                        font.pixelSize: Theme.fontSizeMedium
                    }

                    // By index, so that rows outlive the frequent updates and keep their hover.
                    Repeater {
                        model: root.overview?.rows.length ?? 0

                        SessionRow {
                            required property int index

                            width: list.width
                            entry: root.overview?.rows[index] ?? ({})
                            levelColor: root.levelColor
                            icons: root.pluginData.icons ?? ""
                            onPicked: root.show(entry.target)
                        }
                    }
                }
            }
        }
    }
}
