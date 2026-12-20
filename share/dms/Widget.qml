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

    // The row being renamed, as it was, and the name typed so far. The rows can move meanwhile.
    property var renaming: null
    property string draft: ""

    property var overview: null
    // `ls --json`'s, for the footer.
    property var hosts: []
    // Asked for each time the popout opens: Rex has no event for them.
    property var ports: []
    property var forwards: []
    // Typing a new host's label and addresses.
    property bool addingHost: false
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

    function run(command, target) {
        Quickshell.execDetached([root.bin, command, target]);
    }

    function query(process) {
        if (!process.running)
            process.running = true;
    }

    function refresh() {
        root.query(portsQuery);
        root.query(forwardsQuery);
    }

    // Through the daemon, which forwards the port first when the pane is on another machine.
    function openPort(port) {
        opener.command = [root.bin, "open", "--block", port.block, port.url];
        opener.running = true;
    }

    function show(target) {
        root.run("show", target);
        root.closePopout();
    }

    function rename(entry) {
        root.draft = entry.name;
        root.renaming = entry;
    }

    function finishRename() {
        // Unchanged, an unnamed tab keeps going by its program.
        if (root.draft !== root.renaming.name)
            Quickshell.execDetached([root.bin, "rename", "--", root.renaming.target, root.draft]);
        root.renaming = null;
    }

    // Only a rename takes the keyboard. With it, closing would refocus the window from before,
    // which hides the tab just shown: it is on a special workspace.
    function updateFocus() {
        if (!root.popout)
            return;
        const typing = root.renaming !== null || root.addingHost;
        root.popout.customKeyboardFocus = typing ? null : WlrKeyboardFocus.None;
        root.popout.hoverDismissSuspended = typing;
    }

    onPopoutChanged: updateFocus()
    onRenamingChanged: updateFocus()
    onAddingHostChanged: updateFocus()

    Connections {
        target: root.popout

        function onShouldBeVisibleChanged() {
            if (root.popout.shouldBeVisible)
                return root.refresh();
            root.renaming = null;
            root.addingHost = false;
        }
    }

    // A point of an item in a layer, on its screen. Qt takes a layer to be at its screen's corner.
    function onScreen(item, x, y) {
        const layer = item.QsWindow.window;
        const { anchors, margins, screen } = layer;
        const left = anchors.left ? margins.left : anchors.right ? screen.width - margins.right - layer.width : 0;
        const top = anchors.top ? margins.top : anchors.bottom ? screen.height - margins.bottom - layer.height : 0;
        const point = item.mapToItem(null, x, y);
        return { screen, x: left + point.x, y: top + point.y };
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
            onRead: line => {
                const listing = JSON.parse(line);
                root.overview = listing.overview;
                root.hosts = listing.hosts ?? [];
            }
        }
        onRunningChanged: {
            if (running)
                return;
            root.overview = null;
            restart.start();
        }
    }

    Process {
        id: portsQuery

        command: [root.bin, "ports", "--json"]
        stdout: StdioCollector {
            onStreamFinished: root.ports = JSON.parse(text || "[]")
        }
    }

    Process {
        id: forwardsQuery

        command: [root.bin, "forwards", "--json"]
        stdout: StdioCollector {
            onStreamFinished: root.forwards = JSON.parse(text || "[]")
        }
    }

    // A forward made or stopped changes the footer.
    Process {
        id: opener

        onExited: root.query(forwardsQuery)
    }

    Process {
        id: unforward

        onExited: root.query(forwardsQuery)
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
            onParentPopoutChanged: root.popout = parentPopout

            RowMenu {
                id: menu

                transientSurfaceTracker: root.popout?.transientSurfaceTracker ?? null
                ports: root.ports
                onPortRequested: port => root.openPort(port)
                onRenameRequested: root.rename(entry)
                onPicked: command => {
                    root.run(command, entry.target);
                    // It shows the new tab.
                    if (command === "new-tab")
                        root.closePopout();
                }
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
                            id: row

                            required property int index

                            width: list.width
                            entry: root.overview?.rows[index] ?? ({})
                            levelColor: root.levelColor
                            icons: root.pluginData.icons ?? ""
                            draft: root.renaming && root.renaming.target === entry.target ? root.draft : null
                            onPicked: root.show(entry.target)
                            onMenuRequested: (x, y) => {
                                const at = root.onScreen(row, x, y);
                                menu.openFor(entry, at.screen, at.x, at.y);
                            }
                            onEdited: text => root.draft = text
                            onRenamed: root.finishRename()
                            onRenameCancelled: root.renaming = null
                        }
                    }
                }
            }

            Footer {
                id: footer

                width: parent.width
                visible: root.online
                forwards: root.forwards
                hosts: root.hosts
                onAddingChanged: root.addingHost = adding
                onStopRequested: local => {
                    unforward.command = [root.bin, "unforward", String(local)];
                    unforward.running = true;
                }
                onBrowseRequested: local => Quickshell.execDetached(["xdg-open", `http://localhost:${local}/`])
                onHostAdded: (label, endpoints) => Quickshell.execDetached([root.bin, "add-host", "--", label, ...endpoints])
                onHostRemoved: label => Quickshell.execDetached([root.bin, "remove-host", "--", label])

                // Each time collapsed, so that the list comes first.
                Connections {
                    target: root.popout

                    function onShouldBeVisibleChanged() {
                        footer.expanded = false;
                    }
                }
            }
        }
    }
}
