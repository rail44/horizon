// -*- mode: Bluespec; -*-
/**
 * The workspace as one tab group, each tab a tree of panes at most two
 * splits deep, each pane showing a terminal session or a view of none:
 * what opening, splitting, closing, showing and ending do to the tabs, the
 * shown tab, the focus and the sessions, and what each operation returns.
 * `model.rs` replays this module's runs on `Workspace`.
 *
 * Panes and sessions are numbered in the order they are made; the
 * workspace starts as `Workspace::mvp()` does, with pane 0 showing
 * session 0, terminal #1.
 */
module workspace {
  /// A tab: its tree, and the pane focus goes to when the tab is shown.
  /// `cols` are the children of a split along `axis` ("H": left to right,
  /// "V": top to bottom); a child of one pane is that pane, a child of
  /// more is a split of them along the other axis. A tab of one pane is
  /// `[[pane]]` along "H".
  type Tab = { axis: str, cols: List[List[int]], active: int }

  /// What the last operation returned, with -1 for none.
  type Answer =
    | Nothing
    | Flag(bool)
    | NewSession(int)
    | PaneOf(int)
    | Sessions(List[int])
    | SessionOf(int)
    | PaneClosed(int)
    | TabClosed(List[int])
    | NoClose

  var tabs: List[Tab]
  /// The index of the shown tab; -1 with no tab.
  var shown: int
  /// The focused pane; -1 with no pane.
  var focus: int
  /// Every session the workspace has, shown or not, with its display
  /// number.
  var sessions: int -> int
  /// The session each pane shows; `VIEW` for a view of none.
  var shows: int -> int
  var answer: Answer

  var nextPane: int
  var nextSession: int
  var nextNumber: int

  pure val FLAGS = Set(true, false)
  pure val AXES = Set("H", "V")
  pure val VIEW = -1

  // -- Helpers -------------------------------------------------------------

  pure def other(axis: str): str = if (axis == "H") "V" else "H"

  pure def holds(list: List[int], x: int): bool =
    list.indices().exists(i => list[i] == x)

  pure def indexOf(list: List[int], x: int): int =
    list.indices().fold(-1, (found, i) => if (found == -1 and list[i] == x) i else found)

  pure def insertAfter(list: List[a], at: int, x: a): List[a] =
    list.slice(0, at + 1).append(x).concat(list.slice(at + 1, list.length()))

  pure def without(m: int -> int, gone: Set[int]): int -> int =
    m.keys().exclude(gone).mapBy(k => m.get(k))

  /// The panes of `tab`, in the order they are drawn.
  pure def flat(tab: Tab): List[int] = tab.cols.foldl([], (drawn, col) => drawn.concat(col))

  pure def colOf(tab: Tab, pane: int): int =
    tab.cols.indices().fold(-1, (found, c) => if (holds(tab.cols[c], pane)) c else found)

  /// Whether a split of `target` along `axis` leaves `tab` two splits
  /// deep at most: a pane of an inner split is split along that split's
  /// axis only.
  pure def fits(tab: Tab, target: int, axis: str): bool =
    tab.cols[colOf(tab, target)].length() == 1 or axis != tab.axis

  /// `tab` with `pane` after `target` along `axis`.
  pure def split(tab: Tab, target: int, axis: str, pane: int): Tab =
    val c = colOf(tab, target)
    val col = tab.cols[c]
    if (tab.cols.length() == 1 and col.length() == 1)
      { ...tab, axis: axis, cols: [[target], [pane]] }
    else if (col.length() == 1 and axis == tab.axis)
      { ...tab, cols: insertAfter(tab.cols, c, [pane]) }
    else
      { ...tab, cols: tab.cols.replaceAt(c, insertAfter(col, indexOf(col, target), pane)) }

  /// `tab` without `pane`, which is not its only pane: a split left with
  /// one child is that child.
  pure def remove(tab: Tab, pane: int): Tab =
    val cols = tab.cols.foldl([], (kept, col) =>
      if (col.select(p => p != pane).length() == 0) kept
      else kept.append(col.select(p => p != pane)))
    if (cols.length() == 1 and cols[0].length() > 1)
      { ...tab, axis: other(tab.axis), cols: cols[0].foldl([], (kept, p) => kept.append([p])) }
    else if (cols.length() == 1)
      { ...tab, axis: "H", cols: cols }
    else
      { ...tab, cols: cols }

  /// The index of the tab `pane` is in.
  def tabOf(pane: int): int =
    tabs.indices().fold(-1, (found, i) => if (holds(flat(tabs[i]), pane)) i else found)

  def panes: Set[int] = shows.keys()

  def sessionPanes: Set[int] = panes.filter(p => shows.get(p) != VIEW)

  def visible: List[int] = if (shown == -1) [] else flat(tabs[shown])

  /// The pane showing `session`, or -1.
  def paneOf(session: int): int =
    panes.fold(-1, (found, p) => if (shows.get(p) == session) p else found)

  /// The sessions the panes of `tab` show, in the order the panes were
  /// made.
  def sessionsIn(tab: Tab): List[int] =
    0.to(nextPane - 1).fold([], (found, p) =>
      if (holds(flat(tab), p)) if (shows.get(p) != VIEW) found.append(shows.get(p)) else found
      else found)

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
    val gone = flat(tabs[i])
    all {
      tabs' = rest,
      shown' = nextShown,
      focus' = if (nextShown == -1) -1 else rest[nextShown].active,
      shows' = shows.without(gone.indices().map(k => gone[k])),
    }
  }

  /// Takes `pane` out of its tab; its session stays. A tab left with no
  /// pane closes. A tab that loses its active pane makes its first pane
  /// active, and focus that was on `pane` goes there.
  action detach(pane: int): bool = {
    val i = tabOf(pane)
    val tab = tabs[i]
    if (flat(tab).length() == 1) closeTabAt(i)
    else {
      val rest = remove(tab, pane)
      val active = if (tab.active == pane) flat(rest)[0] else tab.active
      all {
        tabs' = tabs.replaceAt(i, { ...rest, active: active }),
        shown' = shown,
        focus' = if (focus == pane) active else focus,
        shows' = shows.without(Set(pane)),
      }
    }
  }

  /// Puts a new pane showing `session` (`VIEW`: none) after `target` along
  /// `axis`, shown and focused when `activate`.
  action splitBeside(target: int, axis: str, session: int, activate: bool): bool = {
    val i = tabOf(target)
    val tab = tabs[i]
    val p = nextPane
    all {
      tabs' = tabs.replaceAt(i, {
        ...split(tab, target, axis, p),
        active: if (activate) p else tab.active,
      }),
      shown' = if (activate) i else shown,
      focus' = if (activate) p else focus,
      shows' = shows.put(p, session),
      nextPane' = p + 1,
    }
  }

  /// A new tab at the end with a pane showing `session` (`VIEW`: none).
  /// Unless `activate`, the tab shown and the focus stay where they were,
  /// when there was a tab.
  action openTab(session: int, activate: bool): bool = {
    val p = nextPane
    val stay = not(activate) and tabs.length() > 0
    all {
      tabs' = tabs.append({ axis: "H", cols: [[p]], active: p }),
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
    tabs' = [{ axis: "H", cols: [[0]], active: 0 }],
    shown' = 0,
    focus' = 0,
    sessions' = Map(0 -> 1),
    shows' = Map(0 -> 0),
    answer' = Nothing,
    nextPane' = 1,
    nextSession' = 1,
    nextNumber' = 2,
  }

  /// `open_tab_with_new_session_activated`.
  action OpenTab = {
    nondet activate = FLAGS.oneOf()
    all {
      openTab(nextSession, activate),
      newSession(nextSession),
      answer' = NewSession(nextSession),
    }
  }

  /// `open_tab_with_view_activated`.
  action OpenView = {
    nondet activate = FLAGS.oneOf()
    all { openTab(VIEW, activate), sameSessions, answer' = PaneOf(nextPane) }
  }

  /// `split_session_with_new_session`, beside a pane showing a session.
  action Split = all {
    sessionPanes.size() > 0,
    nondet target = sessionPanes.oneOf()
    nondet axis = AXES.filter(a => fits(tabs[tabOf(target)], target, a)).oneOf()
    nondet activate = FLAGS.oneOf()
    all {
      splitBeside(target, axis, nextSession, activate),
      newSession(nextSession),
      answer' = NewSession(nextSession),
    },
  }

  /// `split_session_with_view`, beside a pane showing a session.
  action SplitView = all {
    sessionPanes.size() > 0,
    nondet target = sessionPanes.oneOf()
    nondet axis = AXES.filter(a => fits(tabs[tabOf(target)], target, a)).oneOf()
    nondet activate = FLAGS.oneOf()
    all { splitBeside(target, axis, VIEW, activate), sameSessions, answer' = PaneOf(nextPane) },
  }

  /// `close_pane_or_tab`, on a pane the workspace has or had.
  action ClosePaneOrTab = {
    nondet pane = 0.to(nextPane - 1).oneOf()
    if (not(panes.contains(pane)))
      all { sameLayout, sameSessions, answer' = NoClose }
    else if (flat(tabs[tabOf(pane)]).length() > 1)
      all {
        detach(pane),
        nextPane' = nextPane,
        sameSessions,
        answer' = PaneClosed(shows.get(pane)),
      }
    else
      all {
        closeTabAt(tabOf(pane)),
        nextPane' = nextPane,
        sameSessions,
        answer' = TabClosed(sessionsIn(tabs[tabOf(pane)])),
      }
  }

  /// `close_pane`: never the last pane of a tab, nor the last on screen.
  action ClosePane = all {
    panes.size() > 0,
    nondet pane = panes.oneOf()
    if (flat(tabs[tabOf(pane)]).length() > 1 and visible.length() > 1)
      all {
        detach(pane),
        nextPane' = nextPane,
        sameSessions,
        answer' = SessionOf(shows.get(pane)),
      }
    else all { sameLayout, sameSessions, answer' = SessionOf(-1) },
  }

  /// `close_tab_in`, with an index past the last now and then.
  action CloseTab = {
    nondet index = 0.to(tabs.length()).oneOf()
    if (index < tabs.length())
      all {
        closeTabAt(index),
        nextPane' = nextPane,
        sameSessions,
        answer' = Sessions(sessionsIn(tabs[index])),
      }
    else all { sameLayout, sameSessions, answer' = Sessions([]) }
  }

  /// `activate_tab_in`, with an index past the last now and then.
  action ActivateTab = {
    nondet index = 0.to(tabs.length()).oneOf()
    if (index < tabs.length())
      all { reveal(tabs[index].active), sameSessions, answer' = Flag(true) }
    else all { sameLayout, sameSessions, answer' = Flag(false) }
  }

  /// `activate_pane`: only a pane on screen.
  action ActivatePane = {
    nondet pane = 0.to(nextPane - 1).oneOf()
    if (holds(visible, pane)) all { reveal(pane), sameSessions, answer' = Flag(true) }
    else all { sameLayout, sameSessions, answer' = Flag(false) }
  }

  /// `reveal_pane`: only a pane the workspace has.
  action RevealPane = {
    nondet pane = 0.to(nextPane - 1).oneOf()
    if (panes.contains(pane)) all { reveal(pane), sameSessions, answer' = Flag(true) }
    else all { sameLayout, sameSessions, answer' = Flag(false) }
  }

  /// `terminate_session`, of a session the workspace has, had, or never
  /// had: the session goes, and its pane with it.
  action Terminate = {
    nondet session = 0.to(nextSession).oneOf()
    val pane = paneOf(session)
    if (not(sessions.keys().contains(session)))
      all { sameLayout, sameSessions, answer' = Flag(false) }
    else
      all {
        sessions' = sessions.without(Set(session)),
        nextSession' = nextSession,
        nextNumber' = nextNumber,
        if (pane == -1) sameLayout else all { detach(pane), nextPane' = nextPane },
        answer' = Flag(true),
      }
  }

  /// `attach_existing_session_to_split_activated`: a session a pane shows
  /// is that pane, shown when `activate`; another goes right of the shown
  /// tab's active pane, or in a new tab when there is none.
  action Attach = {
    nondet session = 0.to(nextSession).oneOf()
    nondet activate = FLAGS.oneOf()
    val pane = paneOf(session)
    if (not(sessions.keys().contains(session)))
      all { sameLayout, sameSessions, answer' = PaneOf(-1) }
    else if (pane != -1)
      all {
        if (activate) reveal(pane) else sameLayout,
        sameSessions,
        answer' = PaneOf(pane),
      }
    else if (shown == -1)
      all { openTab(session, activate), sameSessions, answer' = PaneOf(nextPane) }
    else
      all {
        fits(tabs[shown], tabs[shown].active, "H"),
        splitBeside(tabs[shown].active, "H", session, activate),
        sameSessions,
        answer' = PaneOf(nextPane),
      }
  }

  action step = any {
    OpenTab,
    OpenView,
    Split,
    SplitView,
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

  /// Every pane is in exactly one tab; every tab is in its canonical form,
  /// its active pane one of its own.
  val panesAreInTabs = and {
    tabs.indices().forall(i => and {
      tabs[i].cols.indices().forall(c => tabs[i].cols[c].length() > 0),
      tabs[i].cols.length() > 1 or (tabs[i].cols[0].length() == 1 and tabs[i].axis == "H"),
      holds(flat(tabs[i]), tabs[i].active),
    }),
    panes.forall(p => tabs.indices().filter(i => holds(flat(tabs[i]), p)).size() == 1),
  }

  /// A pane shows a session the workspace has, or none, and no two panes
  /// show the same one.
  val panesShowKnownSessions = and {
    sessionPanes.forall(p => sessions.keys().contains(shows.get(p))),
    sessionPanes.forall(p => sessionPanes.forall(q => p == q or shows.get(p) != shows.get(q))),
  }

  val inv = focusIsShownActive and panesAreInTabs and panesShowKnownSessions
}
