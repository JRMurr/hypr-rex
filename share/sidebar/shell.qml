// The sidebar: every Rex session and its tabs, with what their programs report. Docked on the
// left edge; `quickshell ipc -p <this folder> call sidebar toggle` hides it, and then resting
// the pointer on the edge peeks at it.
//
// REXTILE_BIN is the rextile to run; REXTILE_SIDEBAR_MONITOR names the monitor, such as DP-2.
import QtQuick
import Quickshell
import Quickshell.Io
import Quickshell.Wayland
import "rows.js" as Rows

ShellRoot {
    id: root

    readonly property string bin: Quickshell.env("REXTILE_BIN") || "rextile"
    readonly property string monitor: Quickshell.env("REXTILE_SIDEBAR_MONITOR") || ""
    readonly property int restartDelay: 2000

    property var rows: []
    property bool online: false
    property bool docked: true
    property bool peeking: false

    Theme {
        id: look
    }

    IpcHandler {
        target: "sidebar"

        function toggle(): void {
            root.docked = !root.docked;
            root.peeking = false;
        }

        // The rows as shown, for tests.
        function rows(): string {
            return JSON.stringify(root.rows);
        }
    }

    // The daemon's state, a line at each change. It ends with the daemon.
    Process {
        id: watch

        command: [root.bin, "watch"]
        running: true
        stdout: SplitParser {
            onRead: line => {
                root.rows = Rows.of(JSON.parse(line));
                root.online = true;
            }
        }
        onRunningChanged: {
            if (running)
                return;
            root.online = false;
            restart.start();
        }
    }

    Timer {
        id: restart

        interval: root.restartDelay
        onTriggered: watch.running = true
    }

    PanelWindow {
        id: panel

        readonly property bool open: root.docked || root.peeking

        // The first monitor stands in for one that isn't connected.
        screen: Quickshell.screens.find(s => s.name === root.monitor) ?? Quickshell.screens[0]
        anchors {
            left: true
            top: true
            bottom: true
        }
        implicitWidth: open ? look.width : look.edgeWidth
        exclusiveZone: root.docked ? look.width : 0
        color: open ? look.background : "transparent"
        WlrLayershell.namespace: "rextile-sidebar"

        HoverHandler {
            id: pointer
        }

        Timer {
            running: pointer.hovered && !panel.open
            interval: look.peekDelay
            onTriggered: root.peeking = true
        }

        Timer {
            running: root.peeking && !pointer.hovered
            interval: look.hideDelay
            onTriggered: root.peeking = false
        }

        Flickable {
            anchors.fill: parent
            anchors.margins: look.padding
            visible: panel.open && root.online
            clip: true
            contentHeight: list.height
            boundsBehavior: Flickable.StopAtBounds

            Column {
                id: list

                width: parent.width

                // By index, so that rows outlive the frequent updates and keep their hover.
                Repeater {
                    model: root.rows.length

                    Entry {
                        required property int index

                        width: list.width
                        theme: look
                        entry: root.rows[index] ?? ({})
                        onPicked: {
                            // A host's header shows nothing.
                            if (entry.target)
                                Quickshell.execDetached([root.bin, "show", entry.target]);
                        }
                    }
                }
            }
        }

        Text {
            anchors.centerIn: parent
            visible: panel.open && !root.online
            text: "rextile daemon offline"
            color: look.dim
            font.pixelSize: look.fontSize
        }
    }
}
