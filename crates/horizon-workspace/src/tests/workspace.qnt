// -*- mode: Bluespec; -*-
/**
 * The workspace as a row of tab groups and panes under no group, each tab
 * a tree of panes at most two splits deep, each pane showing a terminal
 * session or a view of none: what opening, splitting, closing, showing and
 * ending do to the groups, their tabs, the focus and the sessions, and
 * what each operation returns. `model.rs` replays this module's runs on
 * `Workspace`.
 *
 * Panes, groups and sessions are numbered in the order they are made; the
 * workspace starts as `Workspace::mvp()` does: group 0 with one tab of
 * pane 0, showing session 0, terminal #1.
 */
module workspace {
  /// A tab: its tree, and the pane focus goes to when the tab is shown.
  /// `cols` are the children of a split along `axis` ("H": left to right,
  /// "V": top to bottom); a child of one pane is that pane, a child of
  /// more is a split of them along the other axis. A tab of one pane is
  /// `[[pane]]` along "H".
  type Tab = { axis: str, cols: List[List[int]], active: int }

  /// Tabs, and the index of the one shown (-1 with none).
  type Group = { tabs: List[Tab], shown: int }

  /// A child of the workspace's row: a group, or a pane under no group.
  /// A row of one child is that child, the root.
  type Cell = G(int) | P(int)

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

  /// The workspace's layout and focus, as the operations below compute
  /// them.
  type W = {
    cells: List[Cell],
    groups: int -> Group,
    focus: int,
    lastGroup: int,
    shows: int -> int,
    nextPane: int,
    nextGroup: int,
  }

  var cells: List[Cell]
  var groups: int -> Group
  /// The focused pane; -1 with none.
  var focus: int
  /// The group that last had focus; -1 with none.
  var lastGroup: int
  /// The session each pane shows; `VIEW` for a view of none.
  var shows: int -> int
  /// Every session the workspace has, shown or not, with its display
  /// number.
  var sessions: int -> int
  var answer: Answer

  var nextPane: int
  var nextGroup: int
  var nextSession: int
  var nextNumber: int

  pure val FLAGS = Set(true, false)
  pure val AXES = Set("H", "V")
  pure val SIDES = Set("L", "R")
  pure val VIEW = -1

  // -- Lists and maps ------------------------------------------------------

  pure def other(axis: str): str = if (axis == "H") "V" else "H"

  pure def holds(list: List[int], x: int): bool =
    list.indices().exists(i => list[i] == x)

  pure def indexOf(list: List[int], x: int): int =
    list.indices().fold(-1, (found, i) => if (found == -1 and list[i] == x) i else found)

  pure def insertAfter(list: List[a], at: int, x: a): List[a] =
    list.slice(0, at + 1).append(x).concat(list.slice(at + 1, list.length()))

  pure def insertBefore(list: List[a], at: int, x: a): List[a] =
    list.slice(0, at).append(x).concat(list.slice(at, list.length()))

  pure def removeAt(list: List[a], at: int): List[a] =
    list.slice(0, at).concat(list.slice(at + 1, list.length()))

  pure def toSet(list: List[int]): Set[int] = list.indices().map(i => list[i])

  pure def drop(m: int -> a, gone: Set[int]): int -> a =
    m.keys().exclude(gone).mapBy(k => m.get(k))

  // -- Tabs ----------------------------------------------------------------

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
  /// one child is that child. A tab that loses its active pane makes its
  /// first pane active.
  pure def remove(tab: Tab, pane: int): Tab =
    val cols = tab.cols.foldl([], (kept, col) =>
      if (col.select(p => p != pane).length() == 0) kept
      else kept.append(col.select(p => p != pane)))
    val shaped =
      if (cols.length() == 1 and cols[0].length() > 1)
        { ...tab, axis: other(tab.axis), cols: cols[0].foldl([], (kept, p) => kept.append([p])) }
      else if (cols.length() == 1)
        { ...tab, axis: "H", cols: cols }
      else
        { ...tab, cols: cols }
    { ...shaped, active: if (tab.active == pane) flat(shaped)[0] else tab.active }

  pure def tabIn(group: Group, pane: int): int =
    group.tabs.indices().fold(-1, (found, i) => if (holds(flat(group.tabs[i]), pane)) i else found)

  pure def shownPanes(group: Group): List[int] =
    if (group.shown == -1) [] else flat(group.tabs[group.shown])

  /// Whether `group`'s one tab is one pane.
  pure def lone(group: Group): bool =
    group.tabs.length() == 1 and group.tabs[0].cols.length() == 1
      and group.tabs[0].cols[0].length() == 1

  /// The index of the tab shown after tab `i` of `n` is gone.
  pure def neighbor(i: int, shown: int, n: int): int =
    if (i == shown) if (i < n - 1) i else n - 2
    else if (i < shown) shown - 1
    else shown

  // -- The row -------------------------------------------------------------

  pure def groupIds(w: W): List[int] =
    w.cells.foldl([], (ids, c) => match c { | G(g) => ids.append(g) | P(_) => ids })

  pure def firstGroup(w: W): int = if (groupIds(w).length() > 0) groupIds(w)[0] else -1

  pure def cellAt(w: W, c: Cell): int =
    w.cells.indices().fold(-1, (found, k) => if (w.cells[k] == c) k else found)

  /// The panes on screen, in the order they are drawn.
  pure def visible(w: W): List[int] =
    w.cells.foldl([], (drawn, c) => match c {
      | G(g) => drawn.concat(shownPanes(w.groups.get(g)))
      | P(p) => drawn.append(p)
    })

  /// The group `pane` is in; -1 for a pane under no group.
  pure def groupOf(w: W, pane: int): int =
    groupIds(w).foldl(-1, (found, g) => if (tabIn(w.groups.get(g), pane) != -1) g else found)

  pure def isLastOfItsTab(w: W, pane: int): bool =
    val g = groupOf(w, pane)
    if (g == -1) false
    else
      val group = w.groups.get(g)
      flat(group.tabs[tabIn(group, pane)]).length() == 1

  /// The group that last had focus while it is there, else the first.
  pure def currentLast(w: W): int =
    if (w.groups.keys().contains(w.lastGroup)) w.lastGroup else firstGroup(w)

  pure def withTab(w: W, g: int, i: int, tab: Tab): W =
    val group = w.groups.get(g)
    { ...w, groups: w.groups.set(g, { ...group, tabs: group.tabs.replaceAt(i, tab) }) }

  // -- Focus ---------------------------------------------------------------

  /// Focus is `pane`: its tab remembers it, and its group is the one that
  /// last had focus.
  pure def noteFocus(w: W, pane: int): W =
    val g = groupOf(w, pane)
    if (g == -1) { ...w, focus: pane }
    else
      val group = w.groups.get(g)
      val i = tabIn(group, pane)
      { ...withTab(w, g, i, { ...group.tabs[i], active: pane }), focus: pane, lastGroup: g }

  /// `pane`'s tab shown, and focus on it.
  pure def reveal(w: W, pane: int): W =
    val g = groupOf(w, pane)
    if (g == -1) noteFocus(w, pane)
    else
      val group = w.groups.get(g)
      noteFocus({ ...w, groups: w.groups.set(g, { ...group, shown: tabIn(group, pane) }) }, pane)

  /// The active pane of `g`'s shown tab, when it is on screen; else -1.
  pure def shownActive(w: W, g: int, drawn: List[int]): int =
    if (not(w.groups.keys().contains(g))) -1
    else if (w.groups.get(g).shown == -1) -1
    else
      val group = w.groups.get(g)
      val active = group.tabs[group.shown].active
      if (holds(drawn, active)) active else -1

  /// After panes or tabs went: focus on a pane still on screen, the
  /// active pane of `preferring`'s shown tab first, then of the group that
  /// last had focus, then where it was, then the first on screen.
  pure def settle(w: W, preferring: int): W =
    val drawn = visible(w)
    if (holds(drawn, w.focus) and preferring == -1) w
    else
      val first = shownActive(w, preferring, drawn)
      val second = if (first != -1) first else shownActive(w, w.lastGroup, drawn)
      val chosen =
        if (second != -1) second
        else if (holds(drawn, w.focus)) w.focus
        else if (drawn.length() > 0) drawn[0]
        else -1
      val focused = if (chosen != -1) noteFocus(w, chosen) else { ...w, focus: -1 }
      if (focused.lastGroup != -1 and not(focused.groups.keys().contains(focused.lastGroup)))
        { ...focused, lastGroup: firstGroup(focused) }
      else focused

  /// The groups but the root's down to one tab of one pane, each with
  /// that pane.
  pure def lonely(w: W): List[(int, int)] =
    if (w.cells.length() == 1) []
    else groupIds(w).foldl([], (found, g) =>
      if (lone(w.groups.get(g))) found.append((g, w.groups.get(g).tabs[0].cols[0][0]))
      else found)

  /// Each group of `lonely` put away, its pane in its place.
  pure def dissolve(w: W): W =
    val gone = lonely(w).foldl(Set(), (ids, pair) => ids.union(Set(pair._1)))
    val left = {
      ...w,
      cells: w.cells.foldl([], (kept, c) => match c {
        | G(g) => if (gone.contains(g)) kept.append(P(w.groups.get(g).tabs[0].cols[0][0]))
                  else kept.append(c)
        | P(_) => kept.append(c)
      }),
      groups: drop(w.groups, gone),
    }
    if (gone.contains(w.lastGroup)) { ...left, lastGroup: firstGroup(left) } else left

  /// `settle`, but focus goes to the pane put in `preferring`'s place when
  /// it was put away.
  pure def settleAfter(w: W, preferring: int, gone: List[(int, int)]): W =
    val inPlace = gone.foldl(-1, (found, pair) =>
      if (preferring != -1 and pair._1 == preferring) pair._2 else found)
    if (inPlace != -1) noteFocus(w, inPlace) else settle(w, preferring)

  // -- Taking out ----------------------------------------------------------

  /// `g`, out of tabs: the root's group stays, with none; another goes.
  pure def emptied(w: W, g: int): W =
    if (w.cells.length() == 1) { ...w, groups: w.groups.set(g, { tabs: [], shown: -1 }) }
    else { ...w, cells: removeAt(w.cells, cellAt(w, G(g))), groups: drop(w.groups, Set(g)) }

  pure def withoutTab(w: W, g: int, i: int): W =
    val group = w.groups.get(g)
    val n = group.tabs.length()
    if (n == 1) emptied(w, g)
    else { ...w, groups: w.groups.set(g, { tabs: removeAt(group.tabs, i), shown: neighbor(i, group.shown, n) }) }

  /// `pane` out of the tree. A root that was that pane alone is a new
  /// group with no tab.
  pure def withoutPane(w: W, pane: int): W =
    val g = groupOf(w, pane)
    val shown = { ...w, shows: drop(w.shows, Set(pane)) }
    if (g == -1)
      if (w.cells.length() == 1)
        {
          ...shown,
          cells: [G(w.nextGroup)],
          groups: w.groups.put(w.nextGroup, { tabs: [], shown: -1 }),
          nextGroup: w.nextGroup + 1,
        }
      else { ...shown, cells: removeAt(w.cells, cellAt(w, P(pane))) }
    else
      val group = w.groups.get(g)
      val i = tabIn(group, pane)
      if (flat(group.tabs[i]).length() == 1) withoutTab(shown, g, i)
      else withTab(shown, g, i, remove(group.tabs[i], pane))

  /// `close_tab_in`: tab `i` of `g` closes with its panes; their sessions
  /// stay.
  pure def closeTab(w: W, g: int, i: int): W =
    val taken = withoutTab({ ...w, shows: drop(w.shows, toSet(flat(w.groups.get(g).tabs[i]))) }, g, i)
    settleAfter(dissolve(taken), g, lonely(taken))

  /// `detach_pane`: `pane` goes; its session stays.
  pure def detach(w: W, pane: int): W =
    val g = groupOf(w, pane)
    val focused = w.focus == pane
    val taken = withoutPane(w, pane)
    val left = dissolve(taken)
    settleAfter(
      if (focused) { ...left, focus: -1 } else left,
      if (focused) g else -1,
      lonely(taken),
    )

  // -- Putting in ----------------------------------------------------------

  /// The group a new tab goes in: the focused pane's; at the cursor, a
  /// group made in the place of a focused pane under no group; else the
  /// group that last had focus; else a new one right of the rest.
  pure def groupForNewTab(w: W, atCursor: bool): (W, int) =
    val around = if (w.focus == -1) -1 else groupOf(w, w.focus)
    if (around != -1) (w, around)
    else if (atCursor and w.focus != -1)
      (
        {
          ...w,
          cells: w.cells.replaceAt(cellAt(w, P(w.focus)), G(w.nextGroup)),
          groups: w.groups.put(w.nextGroup, {
            tabs: [{ axis: "H", cols: [[w.focus]], active: w.focus }],
            shown: 0,
          }),
          nextGroup: w.nextGroup + 1,
        },
        w.nextGroup,
      )
    else if (currentLast(w) != -1) (w, currentLast(w))
    else
      (
        {
          ...w,
          cells: w.cells.append(G(w.nextGroup)),
          groups: w.groups.put(w.nextGroup, { tabs: [], shown: -1 }),
          nextGroup: w.nextGroup + 1,
        },
        w.nextGroup,
      )

  /// A new tab, shown and focused, of a pane showing `session`.
  pure def openTab(w: W, session: int, atCursor: bool): W =
    val placed = groupForNewTab(w, atCursor)
    val v = placed._1
    val g = placed._2
    val p = v.nextPane
    val group = v.groups.get(g)
    noteFocus(
      {
        ...v,
        groups: v.groups.set(g, {
          tabs: group.tabs.append({ axis: "H", cols: [[p]], active: p }),
          shown: group.tabs.length(),
        }),
        shows: v.shows.put(p, session),
        nextPane: p + 1,
      },
      p,
    )

  /// `after`, but unless `activate`, each group shows what it showed in
  /// `before`, and focus is where it was when it is still on screen.
  pure def keeping(before: W, after: W, activate: bool): W =
    if (activate) after
    else
      val restored = {
        ...after,
        groups: after.groups.keys().mapBy(g =>
          if (not(before.groups.keys().contains(g))) after.groups.get(g)
          else if (before.groups.get(g).shown == -1) after.groups.get(g)
          else { ...after.groups.get(g), shown: before.groups.get(g).shown }),
      }
      if (holds(visible(restored), before.focus))
        { ...restored, focus: before.focus, lastGroup: before.lastGroup }
      else restored

  /// Whether a pane can be split along `axis` here: under no group, only
  /// along the row.
  pure def fitsAt(w: W, target: int, axis: str): bool =
    val g = groupOf(w, target)
    if (g == -1) axis == "H"
    else
      val group = w.groups.get(g)
      fits(group.tabs[tabIn(group, target)], target, axis)

  /// A new pane showing `session` after `target` along `axis`, shown and
  /// focused when `activate`.
  pure def splitPane(w: W, target: int, axis: str, session: int, activate: bool): W =
    val p = w.nextPane
    val g = groupOf(w, target)
    val placed =
      if (g == -1) { ...w, cells: insertAfter(w.cells, cellAt(w, P(target)), P(p)) }
      else
        val group = w.groups.get(g)
        val i = tabIn(group, target)
        withTab(w, g, i, split(group.tabs[i], target, axis, p))
    val made = { ...placed, shows: placed.shows.put(p, session), nextPane: p + 1 }
    if (activate) reveal(made, p) else made

  /// A new pane showing `session` beside the whole of group `g`, on
  /// `side`.
  pure def splitGroup(w: W, g: int, side: str, session: int, activate: bool): W =
    val p = w.nextPane
    val k = cellAt(w, G(g))
    val made = {
      ...w,
      cells: if (side == "L") insertBefore(w.cells, k, P(p)) else insertAfter(w.cells, k, P(p)),
      shows: w.shows.put(p, session),
      nextPane: p + 1,
    }
    if (activate) reveal(made, p) else made

  /// The sessions the panes of `tab` show, in the order the panes were
  /// made.
  pure def sessionsIn(w: W, tab: Tab): List[int] =
    0.to(w.nextPane - 1).fold([], (found, p) =>
      if (not(holds(flat(tab), p))) found
      else if (w.shows.get(p) == VIEW) found
      else found.append(w.shows.get(p)))

  // -- State ---------------------------------------------------------------

  def now: W = {
    cells: cells,
    groups: groups,
    focus: focus,
    lastGroup: lastGroup,
    shows: shows,
    nextPane: nextPane,
    nextGroup: nextGroup,
  }

  def panes: Set[int] = shows.keys()

  def sessionPanes: Set[int] = panes.filter(p => shows.get(p) != VIEW)

  def paneOf(session: int): int =
    panes.fold(-1, (found, p) => if (shows.get(p) == session) p else found)

  action becomes(w: W): bool = all {
    cells' = w.cells,
    groups' = w.groups,
    focus' = w.focus,
    lastGroup' = w.lastGroup,
    shows' = w.shows,
    nextPane' = w.nextPane,
    nextGroup' = w.nextGroup,
  }

  action newSession: bool = all {
    sessions' = sessions.put(nextSession, nextNumber),
    nextSession' = nextSession + 1,
    nextNumber' = nextNumber + 1,
  }

  action sameSessions: bool = all {
    sessions' = sessions,
    nextSession' = nextSession,
    nextNumber' = nextNumber,
  }

  // -- The operations ------------------------------------------------------

  action init = all {
    cells' = [G(0)],
    groups' = Map(0 -> { tabs: [{ axis: "H", cols: [[0]], active: 0 }], shown: 0 }),
    focus' = 0,
    lastGroup' = 0,
    shows' = Map(0 -> 0),
    sessions' = Map(0 -> 1),
    answer' = Nothing,
    nextPane' = 1,
    nextGroup' = 1,
    nextSession' = 1,
    nextNumber' = 2,
  }

  /// `open_tab_with_new_session_activated`.
  action OpenTab = {
    nondet activate = FLAGS.oneOf()
    all {
      becomes(keeping(now, openTab(now, nextSession, false), activate)),
      newSession,
      answer' = NewSession(nextSession),
    }
  }

  /// `open_tab_with_view_activated`.
  action OpenView = {
    nondet activate = FLAGS.oneOf()
    all {
      becomes(keeping(now, openTab(now, VIEW, false), activate)),
      sameSessions,
      answer' = PaneOf(nextPane),
    }
  }

  /// `new_tab_at_cursor_with_new_session`, outside workspace mode: at the
  /// focused pane.
  action NewTabHere = all {
    becomes(openTab(now, nextSession, true)),
    newSession,
    answer' = NewSession(nextSession),
  }

  /// `split_session_with_new_session`, beside a pane showing a session.
  action Split = all {
    sessionPanes.size() > 0,
    nondet target = sessionPanes.oneOf()
    nondet axis = AXES.filter(a => fitsAt(now, target, a)).oneOf()
    nondet activate = FLAGS.oneOf()
    all {
      becomes(splitPane(now, target, axis, nextSession, activate)),
      newSession,
      answer' = NewSession(nextSession),
    },
  }

  /// `split_session_with_view`, beside a pane showing a session.
  action SplitView = all {
    sessionPanes.size() > 0,
    nondet target = sessionPanes.oneOf()
    nondet axis = AXES.filter(a => fitsAt(now, target, a)).oneOf()
    nondet activate = FLAGS.oneOf()
    all {
      becomes(splitPane(now, target, axis, VIEW, activate)),
      sameSessions,
      answer' = PaneOf(nextPane),
    },
  }

  /// The groups whose strip the cursor reaches: those with a tab.
  def strips: Set[int] = toSet(groupIds(now)).filter(g => groups.get(g).tabs.length() > 0)

  /// `split_cursor_with_new_session`, the cursor on a group's strip.
  action SplitGroup = all {
    strips.size() > 0,
    nondet group = strips.oneOf()
    nondet side = SIDES.oneOf()
    nondet activate = FLAGS.oneOf()
    all {
      becomes(splitGroup(now, group, side, nextSession, activate)),
      newSession,
      answer' = NewSession(nextSession),
    },
  }

  /// `split_cursor_with_view`, the cursor on a group's strip.
  action SplitGroupView = all {
    strips.size() > 0,
    nondet group = strips.oneOf()
    nondet side = SIDES.oneOf()
    all {
      becomes(splitGroup(now, group, side, VIEW, true)),
      sameSessions,
      answer' = PaneOf(nextPane),
    },
  }

  /// `close_pane_or_tab`, on a pane the workspace has or had.
  action ClosePaneOrTab = {
    nondet pane = 0.to(nextPane - 1).oneOf()
    if (not(panes.contains(pane)))
      all { becomes(now), sameSessions, answer' = NoClose }
    else if (not(isLastOfItsTab(now, pane)))
      all { becomes(detach(now, pane)), sameSessions, answer' = PaneClosed(shows.get(pane)) }
    else
      val g = groupOf(now, pane)
      val i = tabIn(groups.get(g), pane)
      all {
        becomes(closeTab(now, g, i)),
        sameSessions,
        answer' = TabClosed(sessionsIn(now, groups.get(g).tabs[i])),
      }
  }

  /// `close_pane`: never the last pane of a tab, nor the last on screen.
  action ClosePane = all {
    panes.size() > 0,
    nondet pane = panes.oneOf()
    if (isLastOfItsTab(now, pane) or visible(now).length() <= 1)
      all { becomes(now), sameSessions, answer' = SessionOf(-1) }
    else all { becomes(detach(now, pane)), sameSessions, answer' = SessionOf(shows.get(pane)) },
  }

  /// `close_tab_in`, with an index past the last now and then.
  action CloseTab = all {
    groupIds(now).length() > 0,
    nondet group = toSet(groupIds(now)).oneOf()
    nondet index = 0.to(groups.get(group).tabs.length()).oneOf()
    if (index < groups.get(group).tabs.length())
      all {
        becomes(closeTab(now, group, index)),
        sameSessions,
        answer' = Sessions(sessionsIn(now, groups.get(group).tabs[index])),
      }
    else all { becomes(now), sameSessions, answer' = Sessions([]) },
  }

  /// `activate_tab_in`, with an index past the last now and then.
  action ActivateTab = all {
    groupIds(now).length() > 0,
    nondet group = toSet(groupIds(now)).oneOf()
    nondet index = 0.to(groups.get(group).tabs.length()).oneOf()
    if (index < groups.get(group).tabs.length())
      all {
        becomes(reveal(now, groups.get(group).tabs[index].active)),
        sameSessions,
        answer' = Flag(true),
      }
    else all { becomes(now), sameSessions, answer' = Flag(false) },
  }

  /// `activate_pane`: only a pane on screen.
  action ActivatePane = {
    nondet pane = 0.to(nextPane - 1).oneOf()
    if (holds(visible(now), pane))
      all { becomes(noteFocus(now, pane)), sameSessions, answer' = Flag(true) }
    else all { becomes(now), sameSessions, answer' = Flag(false) }
  }

  /// `reveal_pane`: only a pane the workspace has.
  action RevealPane = {
    nondet pane = 0.to(nextPane - 1).oneOf()
    if (panes.contains(pane))
      all { becomes(reveal(now, pane)), sameSessions, answer' = Flag(true) }
    else all { becomes(now), sameSessions, answer' = Flag(false) }
  }

  /// `terminate_session`, of a session the workspace has, had, or never
  /// had: the session goes, and its pane with it.
  action Terminate = {
    nondet session = 0.to(nextSession).oneOf()
    val pane = paneOf(session)
    if (not(sessions.keys().contains(session)))
      all { becomes(now), sameSessions, answer' = Flag(false) }
    else
      all {
        becomes(if (pane == -1) now else detach(now, pane)),
        sessions' = drop(sessions, Set(session)),
        nextSession' = nextSession,
        nextNumber' = nextNumber,
        answer' = Flag(true),
      }
  }

  /// `attach_existing_session_to_split_activated`: a session a pane shows
  /// is that pane, shown when `activate`; another goes right of the shown
  /// active pane of the group that last had focus, else of the focused
  /// pane, else in a new tab.
  action Attach = {
    nondet session = 0.to(nextSession).oneOf()
    nondet activate = FLAGS.oneOf()
    val pane = paneOf(session)
    val last = currentLast(now)
    val target =
      if (last == -1) focus
      else if (groups.get(last).shown == -1) focus
      else groups.get(last).tabs[groups.get(last).shown].active
    if (not(sessions.keys().contains(session)))
      all { becomes(now), sameSessions, answer' = PaneOf(-1) }
    else if (pane != -1)
      all {
        becomes(if (activate) reveal(now, pane) else now),
        sameSessions,
        answer' = PaneOf(pane),
      }
    else if (target == -1)
      all {
        becomes(keeping(now, openTab(now, session, false), activate)),
        sameSessions,
        answer' = PaneOf(nextPane),
      }
    else
      all {
        fitsAt(now, target, "H"),
        becomes(splitPane(now, target, "H", session, activate)),
        sameSessions,
        answer' = PaneOf(nextPane),
      }
  }

  action step = any {
    OpenTab,
    OpenView,
    NewTabHere,
    Split,
    SplitView,
    SplitGroup,
    SplitGroupView,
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

  /// Focus is on screen, on the shown active pane of its group; there is
  /// none only with nothing on screen.
  val focusIsOnScreen = and {
    if (visible(now).length() == 0) focus == -1 else holds(visible(now), focus),
    focus == -1 or groupOf(now, focus) == -1
      or shownActive(now, groupOf(now, focus), visible(now)) == focus,
  }

  /// The row names each group once; a group but the root's has a tab;
  /// every tab is in its canonical form, its active pane one of its own;
  /// every pane is in one place.
  val layoutIsWhole = and {
    cells.length() > 0,
    toSet(groupIds(now)) == groups.keys(),
    groupIds(now).length() == groups.keys().size(),
    cells.length() == 1 or groupIds(now).foldl(true, (ok, g) => ok and groups.get(g).tabs.length() > 0),
    groups.keys().forall(g => groups.get(g).tabs.indices().forall(i => and {
      groups.get(g).tabs[i].cols.indices().forall(c => groups.get(g).tabs[i].cols[c].length() > 0),
      groups.get(g).tabs[i].cols.length() > 1
        or (groups.get(g).tabs[i].cols[0].length() == 1 and groups.get(g).tabs[i].axis == "H"),
      holds(flat(groups.get(g).tabs[i]), groups.get(g).tabs[i].active),
    })),
    panes.forall(p =>
      groups.keys().filter(g => tabIn(groups.get(g), p) != -1).size()
        + cells.indices().filter(k => cells[k] == P(p)).size() == 1),
  }

  /// A pane shows a session the workspace has, or none, and no two panes
  /// show the same one.
  val panesShowKnownSessions = and {
    sessionPanes.forall(p => sessions.keys().contains(shows.get(p))),
    sessionPanes.forall(p => sessionPanes.forall(q => p == q or shows.get(p) != shows.get(q))),
  }

  val inv = focusIsOnScreen and layoutIsWhole and panesShowKnownSessions
}
