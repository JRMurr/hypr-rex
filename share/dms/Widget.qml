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

    // The action being typed for, on a row's target, and the text so far. The rows can move meanwhile.
    property var editing: null
    property string draft: ""

    property var overview: null
    // `ls --json`'s, for the footer.
    property var hosts: []
    // `rextile actions --json`'s. Asked for when the popout opens, and while it is open when what
    // they act on changes: it asks every pane for its ports, which takes a while.
    property var actions: []
    property string actedOn: ""
    // Those that show a tab, which the popout would hide.
    readonly property var showing: ["new-tab"]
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

    // Asked while an answer is on its way, asks again after it: that one may be out of date.
    function refresh() {
        actionsQuery.again = actionsQuery.running;
        actionsQuery.running = true;
    }

    // What of a listing the actions depend on. Not what programs report, which changes all the time.
    function actsOn(listing) {
        const tabs = s => s.windows.map(w => [w.window_id, w.label, w.blocks.map(b => b.block_id)]);
        const sessions = listing.sessions.map(s => [s.session_id, s.label, s.host, tabs(s)]);
        return JSON.stringify([sessions, listing.hosts, listing.forwards, listing.overview?.focused]);
    }

    // The action with `id` on `target`; undefined before the actions arrive.
    function find(id, target) {
        return root.actions.find(a => a.id === id && a.target === target);
    }

    // With `typed` after its command.
    function runAction(action, typed = []) {
        if (action)
            Quickshell.execDetached([root.bin, ...action.command, ...typed]);
    }

    function pick(action) {
        if (action.input.kind !== "none")
            return root.edit(action);
        root.runAction(action);
        if (root.showing.includes(action.id))
            root.closePopout();
    }

    function show(target) {
        root.run("show", target);
        root.closePopout();
    }

    function edit(action) {
        root.draft = action.input.initial ?? "";
        root.editing = action;
    }

    function finishEdit() {
        const initial = root.editing.input.initial ?? "";
        // Unchanged, an unnamed tab keeps going by its program.
        if (root.draft !== initial)
            root.runAction(root.editing, root.draft === "" ? [] : [root.draft]);
        root.editing = null;
    }

    // Only typing takes the keyboard. With it, closing would refocus the window from before,
    // which hides the tab just shown: it is on a special workspace.
    function updateFocus() {
        if (!root.popout)
            return;
        const typing = root.editing !== null || root.addingHost;
        root.popout.customKeyboardFocus = typing ? null : WlrKeyboardFocus.None;
        root.popout.hoverDismissSuspended = typing;
    }

    onPopoutChanged: updateFocus()
    onEditingChanged: updateFocus()
    onAddingHostChanged: updateFocus()

    Connections {
        target: root.popout

        function onShouldBeVisibleChanged() {
            if (root.popout.shouldBeVisible)
                return root.refresh();
            root.editing = null;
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
                root.forwards = listing.forwards ?? [];
                const actedOn = root.actsOn(listing);
                const changed = actedOn !== root.actedOn;
                root.actedOn = actedOn;
                if (changed && root.popout?.shouldBeVisible)
                    root.refresh();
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
        id: actionsQuery

        property bool again: false

        command: [root.bin, "actions", "--json"]
        stdout: StdioCollector {
            onStreamFinished: root.actions = JSON.parse(text || "[]")
        }
        onRunningChanged: {
            if (!running && again)
                root.refresh();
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
            onParentPopoutChanged: root.popout = parentPopout

            RowMenu {
                id: menu

                transientSurfaceTracker: root.popout?.transientSurfaceTracker ?? null
                actions: root.actions
                onPicked: action => root.pick(action)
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
                            draft: root.editing && root.editing.target === entry.target ? root.draft : null
                            onPicked: root.show(entry.target)
                            onMenuRequested: (x, y) => {
                                const at = root.onScreen(row, x, y);
                                menu.openFor(entry, at.screen, at.x, at.y);
                            }
                            onEdited: text => root.draft = text
                            onRenamed: root.finishEdit()
                            onRenameCancelled: root.editing = null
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
                onStopRequested: local => root.runAction(root.find("stop-forward", String(local)))
                onBrowseRequested: local => Quickshell.execDetached(["xdg-open", `http://localhost:${local}/`])
                onHostAdded: (label, endpoints) => root.runAction(root.find("add-host", null), [label, ...endpoints])
                onHostRemoved: label => root.runAction(root.find("remove-host", label))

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
