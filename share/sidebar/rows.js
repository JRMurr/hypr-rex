// The daemon's state as the sidebar's rows.
.pragma library

// Rex's names for a tab nobody named.
const UNNAMED_TAB = /^(|Shell|Window [0-9a-f]{8})$/;

const NEEDS = {
    permission: "Needs approval",
    question: "Question",
    auth: "Needs sign-in",
};

// A tab's status: its word, and the theme colour to show it in.
function status(tab) {
    const { state, kind } = tab.status;
    if (state === "blocked")
        return { word: NEEDS[kind] ?? "Needs input", color: "needsUser" };
    if (state === "error")
        return { word: "Error", color: "error" };
    if (state === "working")
        return { word: "Working", color: "working" };
    if (tab.unseen_done)
        return { word: "Done", color: "done" };
    if (state === "done")
        return { word: "Done", color: "dim" };

    const reports = tab.blocks.some(block => block.records.length > 0);
    return { word: reports ? "Idle" : "", color: "dim" };
}

// A tab's name; for an unnamed one, the title of its reporting program, or else its first.
function name(tab) {
    if (!UNNAMED_TAB.test(tab.label))
        return tab.label;

    const titled = tab.blocks.filter(block => block.title !== "");
    const block = titled.find(block => block.records.length > 0) ?? titled[0];
    return block?.title ?? tab.label;
}

const DISCONNECTED = { word: "Disconnected", color: "dim" };

// Whether the server holding a session is connected; a host by its label, else Rex itself.
function reachable(state, session) {
    if (!session.host)
        return state.connected !== false;
    const host = (state.hosts ?? []).find(host => host.label === session.host);
    return host?.connected !== false;
}

// Each session's row, followed by its tabs'. A disconnected server's rows are away.
function of(state) {
    const rows = [];
    for (const session of state.sessions) {
        const away = !reachable(state, session);
        // A session on another host is named with it.
        const named = session.host ? `${session.label} @ ${session.host}` : session.label;
        rows.push({
            kind: "session",
            name: named,
            target: session.session_id,
            shown: false,
            away,
            status: away ? DISCONNECTED : null,
        });

        for (const tab of session.windows) {
            rows.push({
                kind: "tab",
                name: name(tab),
                target: tab.window_id,
                shown: tab.shown,
                away,
                status: status(tab),
            });
        }
    }
    return rows;
}
