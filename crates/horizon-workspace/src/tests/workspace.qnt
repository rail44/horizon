// -*- mode: Bluespec; -*-
/**
 * The workspace as one tab group whose tabs each hold a row of panes, every
 * pane showing a terminal session: what opening, splitting, closing,
 * showing and ending do to the tabs, the shown tab, the focus and the
 * sessions. `model.rs` replays this module's runs on `Workspace`.
 *
 * Panes and sessions are numbered in the order they are made; the
 * workspace starts as `Workspace::mvp()` does, with pane 0 showing
 * session 0, terminal #1.
 */
module workspace {
  /// A tab: its panes, left to right, and the one focus goes to when the
  /// tab is shown.
  type Tab = { panes: List[int], active: int }

  var tabs: List[Tab]
  /// The index of the shown tab; -1 with no tab.
  var shown: int
  /// The focused pane; -1 with no pane.
  var focus: int
  /// Every session the workspace has, shown or not, with its display
  /// number.
  var sessions: int -> int
  /// The session each pane shows.
  var shows: int -> int

  var nextPane: int
  var nextSession: int
  var nextNumber: int

  pure val FLAGS = Set(true, false)

  // -- Helpers -------------------------------------------------------------

  pure def holds(list: List[int], x: int): bool =
    list.indices().exists(i => list[i] == x)

  pure def indexOf(list: List[int], x: int): int =
    list.indices().fold(-1, (found, i) => if (found == -1 and list[i] == x) i else found)

  pure def insertAfter(list: List[int], at: int, x: int): List[int] =
    list.slice(0, at + 1).append(x).concat(list.slice(at + 1, list.length()))

  pure def without(m: int -> int, gone: Set[int]): int -> int =
    m.keys().exclude(gone).mapBy(k => m.get(k))

  /// The index of the tab `pane` is in.
  def tabOf(pane: int): int =
    tabs.indices().fold(-1, (found, i) => if (holds(tabs[i].panes, pane)) i else found)

  def panes: Set[int] = shows.keys()

  def visible: List[int] = if (shown == -1) [] else tabs[shown].panes

  /// The pane showing `session`, or -1.
  def paneOf(session: int): int =
    panes.fold(-1, (found, p) => if (shows.get(p) == session) p else found)

  // -- What several operations do ------------------------------------------

  /// Closes the tab at `i` with its panes; their sessions stay. The tab
  /// that took its place is shown, or the last when it was the last, and
  /// focus goes to the shown tab's active pane.
  action closeTabAt(i: int): bool = {
    val n = tabs.length()
    val rest = tabs.slice(0, i).concat(tabs.slice(i + 1, n))
    val nextShown =
      if (rest.length() == 0) -1
      else if (i == shown) if (i < n - 1) i else n - 2
      else if (i < shown) shown - 1
      else shown
    all {
      tabs' = rest,
      shown' = nextShown,
      focus' = if (nextShown == -1) -1 else rest[nextShown].active,
      shows' = shows.without(tabs[i].panes.indices().map(k => tabs[i].panes[k])),
    }
  }

  /// Takes `pane` out of its tab; its session stays. A tab left with no
  /// pane closes. A tab that loses its active pane makes its first pane
  /// active, and focus that was on `pane` goes there.
  action detach(pane: int): bool = {
    val i = tabOf(pane)
    val tab = tabs[i]
    val rest = tab.panes.select(p => p != pane)
    if (rest.length() == 0) closeTabAt(i)
    else {
      val active = if (tab.active == pane) rest[0] else tab.active
      all {
        tabs' = tabs.replaceAt(i, { panes: rest, active: active }),
        shown' = shown,
        focus' = if (focus == pane) active else focus,
        shows' = shows.without(Set(pane)),
      }
    }
  }

  /// Puts a new pane showing `session` right of `target`, shown and
  /// focused when `activate`.
  action splitBeside(target: int, session: int, activate: bool): bool = {
    val i = tabOf(target)
    val tab = tabs[i]
    val p = nextPane
    all {
      tabs' = tabs.replaceAt(i, {
        panes: insertAfter(tab.panes, indexOf(tab.panes, target), p),
        active: if (activate) p else tab.active,
      }),
      shown' = if (activate) i else shown,
      focus' = if (activate) p else focus,
      shows' = shows.put(p, session),
      nextPane' = p + 1,
    }
  }

  /// A new tab at the end with a pane showing `session`. Unless
  /// `activate`, the tab shown and the focus stay where they were, when
  /// there was a tab.
  action openTab(session: int, activate: bool): bool = {
    val p = nextPane
    val stay = not(activate) and tabs.length() > 0
    all {
      tabs' = tabs.append({ panes: [p], active: p }),
      shown' = if (stay) shown else tabs.length(),
      focus' = if (stay) focus else p,
      shows' = shows.put(p, session),
      nextPane' = p + 1,
    }
  }

  action newSession(s: int): bool = all {
    sessions' = sessions.put(s, nextNumber),
    nextSession' = s + 1,
    nextNumber' = nextNumber + 1,
  }

  action sameSessions: bool = all {
    sessions' = sessions,
    nextSession' = nextSession,
    nextNumber' = nextNumber,
  }

  action sameLayout: bool = all {
    tabs' = tabs,
    shown' = shown,
    focus' = focus,
    shows' = shows,
    nextPane' = nextPane,
  }

  /// Shows the tab `pane` is in and focuses `pane`.
  action reveal(pane: int): bool = {
    val i = tabOf(pane)
    all {
      tabs' = tabs.replaceAt(i, { ...tabs[i], active: pane }),
      shown' = i,
      focus' = pane,
      shows' = shows,
      nextPane' = nextPane,
    }
  }

  // -- The operations ------------------------------------------------------

  action init = all {
    tabs' = [{ panes: [0], active: 0 }],
    shown' = 0,
    focus' = 0,
    sessions' = Map(0 -> 1),
    shows' = Map(0 -> 0),
    nextPane' = 1,
    nextSession' = 1,
    nextNumber' = 2,
  }

  /// `open_tab_with_new_session_activated`.
  action OpenTab = {
    nondet activate = FLAGS.oneOf()
    all { openTab(nextSession, activate), newSession(nextSession) }
  }

  /// `split_session_with_new_session`, horizontally, beside any pane.
  action Split = all {
    panes.size() > 0,
    nondet target = panes.oneOf()
    nondet activate = FLAGS.oneOf()
    all { splitBeside(target, nextSession, activate), newSession(nextSession) },
  }

  /// `close_pane_or_tab`.
  action ClosePaneOrTab = all {
    panes.size() > 0,
    nondet pane = panes.oneOf()
    all {
      if (tabs[tabOf(pane)].panes.length() > 1) detach(pane) else closeTabAt(tabOf(pane)),
      nextPane' = nextPane,
      sameSessions,
    },
  }

  /// `close_pane`: never the last pane of a tab, nor the last on screen.
  action ClosePane = all {
    panes.size() > 0,
    nondet pane = panes.oneOf()
    if (tabs[tabOf(pane)].panes.length() > 1 and visible.length() > 1)
      all { detach(pane), nextPane' = nextPane, sameSessions }
    else all { sameLayout, sameSessions },
  }

  /// `close_tab_in`, with an index past the last now and then.
  action CloseTab = {
    nondet index = 0.to(tabs.length()).oneOf()
    if (index < tabs.length())
      all { closeTabAt(index), nextPane' = nextPane, sameSessions }
    else all { sameLayout, sameSessions }
  }

  /// `activate_tab_in`, with an index past the last now and then.
  action ActivateTab = {
    nondet index = 0.to(tabs.length()).oneOf()
    if (index < tabs.length()) all { reveal(tabs[index].active), sameSessions }
    else all { sameLayout, sameSessions }
  }

  /// `activate_pane`: only a pane on screen.
  action ActivatePane = all {
    panes.size() > 0,
    nondet pane = panes.oneOf()
    if (holds(visible, pane)) all { reveal(pane), sameSessions }
    else all { sameLayout, sameSessions },
  }

  /// `reveal_pane`.
  action RevealPane = all {
    panes.size() > 0,
    nondet pane = panes.oneOf()
    all { reveal(pane), sameSessions },
  }

  /// `terminate_session`: the session goes, and its pane with it.
  action Terminate = all {
    sessions.keys().size() > 0,
    nondet session = sessions.keys().oneOf()
    val pane = paneOf(session)
    all {
      sessions' = sessions.without(Set(session)),
      nextSession' = nextSession,
      nextNumber' = nextNumber,
      if (pane == -1) sameLayout else all { detach(pane), nextPane' = nextPane },
    },
  }

  /// `attach_existing_session_to_split_activated`: a session a pane shows
  /// is that pane, shown when `activate`; another goes right of the shown
  /// tab's active pane, or in a new tab when there is none.
  action Attach = all {
    sessions.keys().size() > 0,
    nondet session = sessions.keys().oneOf()
    nondet activate = FLAGS.oneOf()
    val pane = paneOf(session)
    all {
      sameSessions,
      if (pane != -1) if (activate) reveal(pane) else sameLayout
      else if (shown == -1) openTab(session, activate)
      else splitBeside(tabs[shown].active, session, activate),
    },
  }

  action step = any {
    OpenTab,
    Split,
    ClosePaneOrTab,
    ClosePane,
    CloseTab,
    ActivateTab,
    ActivatePane,
    RevealPane,
    Terminate,
    Attach,
  }

  // -- Invariants ----------------------------------------------------------

  /// Focus is the shown tab's active pane, and there is none with no tab.
  val focusIsShownActive =
    if (shown == -1) focus == -1 and tabs.length() == 0
    else focus == tabs[shown].active

  /// Every pane is in exactly one tab, and every tab has a pane.
  val panesAreInTabs = and {
    tabs.indices().forall(i => tabs[i].panes.length() > 0),
    panes.forall(p => tabs.indices().filter(i => holds(tabs[i].panes, p)).size() == 1),
  }

  /// A pane shows a session the workspace has, and no two panes show the
  /// same one.
  val panesShowKnownSessions = and {
    panes.forall(p => sessions.keys().contains(shows.get(p))),
    panes.forall(p => panes.forall(q => p == q or shows.get(p) != shows.get(q))),
  }

  val inv = focusIsShownActive and panesAreInTabs and panesShowKnownSessions
}
