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
// The header of the configured server's sessions.
const LOCAL = "local";

// Each session's row, followed by its tabs'. With other hosts, sessions go under a header per
// server: the configured one first. A disconnected server's rows are away.
function of(state) {
    const local = state.connected !== false;
    const hosts = state.hosts ?? [];
    const up = label => hosts.find(host => host.label === label)?.connected !== false;
    // A relayed session needs both the configured server and its host.
    const away = session =>
        session.host ? !up(session.host) || (session.relayed && !local) : !local;

    if (hosts.length === 0)
        return sessionRows(state.sessions, away, false);

    const rows = header(LOCAL, !local);
    rows.push(...sessionRows(state.sessions.filter(s => !s.host), away, !local));
    for (const host of hosts) {
        rows.push(...header(host.label, !host.connected));
        const held = state.sessions.filter(s => s.host === host.label);
        rows.push(...sessionRows(held, away, !host.connected));
    }
    return rows;
}

function header(name, away) {
    const status = away ? DISCONNECTED : null;
    return [{ kind: "host", name, target: null, shown: false, away, status }];
}

// Rows for `sessions` and their tabs. A session says it is disconnected unless its header does.
function sessionRows(sessions, away, headerAway) {
    const rows = [];
    for (const session of sessions) {
        const gone = away(session);
        rows.push({
            kind: "session",
            name: session.label,
            host: session.host ?? null,
            target: session.session_id,
            shown: false,
            away: gone,
            status: gone && !headerAway ? DISCONNECTED : null,
        });

        for (const tab of session.windows) {
            rows.push({
                kind: "tab",
                name: name(tab),
                target: tab.window_id,
                shown: tab.shown,
                away: gone,
                status: status(tab),
            });
        }
    }
    return rows;
}
