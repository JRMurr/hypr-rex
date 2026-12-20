import QtQuick
import qs.Widgets

// A row's right-click menu. What ends programs asks first.
DContextMenu {
    id: menu

    property var entry: ({})
    property bool confirming: false
    // A `rextile` subcommand for the row's target.
    signal picked(string command)
    signal renameRequested

    readonly property bool isTab: entry.kind === "tab"
    readonly property string ending: isTab ? "Close tab" : "Kill session"

    readonly property var actions: [
        {
            type: "item",
            icon: "edit",
            text: "Rename",
            action: () => menu.renameRequested()
        },
        {
            type: "item",
            icon: "add",
            text: "New tab",
            hidden: isTab,
            action: () => menu.picked("new-tab")
        },
        {
            type: "item",
            icon: "close",
            text: `${ending}…`,
            isDestructive: true,
            keepOpen: true,
            // Later: it replaces the item being clicked.
            action: () => Qt.callLater(() => menu.confirming = true)
        }
    ]
    // Shorter than the actions, so that a double click doesn't confirm.
    readonly property var confirmation: [
        {
            type: "item",
            icon: "close",
            text: `${ending} “${entry.name}”`,
            isDestructive: true,
            action: () => menu.picked(menu.isTab ? "close-tab" : "kill")
        },
        {
            type: "item",
            icon: "undo",
            text: "Cancel"
        }
    ]

    layerNamespace: "rextile:menu"
    menuItems: confirming ? confirmation : actions

    function openFor(row, screen, x, y) {
        entry = row;
        confirming = false;
        open(screen, x, y, false);
    }
}
