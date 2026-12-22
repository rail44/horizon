//! A surface's sheet.

horizon_ui::css_module! {"
    .surface { display: flex; flex-direction: column; min-width: 0; }
    .surface * { box-sizing: border-box; }
    .row, .column { display: flex; gap: var(--u8); min-width: 0; }
    .column { flex-direction: column; }
    /* (What is as wide as it needs is no wider than there is room for.) */
    .column > *, .list > * { max-width: 100%; }
    .row > *, .column > * { min-width: 0; }
    .row.wraps { flex-wrap: wrap; }
    .list { display: flex; flex-direction: column; gap: var(--u4); min-width: 0; }
    .list.across { flex-direction: row; overflow-x: scroll; }
    .list.across > * { flex: none; }
    .card { padding: var(--u12); border: var(--line) solid var(--border-subtle);
            border-radius: var(--radius); }
    .text { overflow-wrap: anywhere; }
    .caption { font-size: var(--meta-size); line-height: var(--meta-line);
               color: var(--text-muted); overflow-wrap: anywhere; }
    .icon { flex: none; display: flex; align-items: center; }
    .linked { overflow-wrap: anywhere; }
    .rule { flex: none; align-self: stretch; height: var(--line);
            background: var(--border-subtle); }
    .rule.upright { width: var(--line); height: auto; }
    .image { display: flex; }
    .image img { max-width: 100%; border-radius: var(--radius); }
    .image.fixed img { height: 100%; }

    .tabs { display: flex; flex-direction: column; gap: var(--u8); min-width: 0; }
    .titles { display: flex; flex-wrap: wrap; gap: var(--u4);
              border-bottom: var(--line) solid var(--border-subtle); }
    .title { padding: var(--u4) var(--u8); font-size: var(--meta-size);
             line-height: var(--meta-line); color: var(--text-muted); cursor: pointer;
             outline: none; border-bottom: var(--line-strong) solid transparent; }
    .title.chosen { color: var(--text); border-bottom-color: var(--accent); }
    .title:focus { color: var(--accent); }

    .pressed { display: flex; flex-direction: column; align-items: flex-start;
               gap: var(--u2); flex: none; }
    .press { display: inline-flex; align-items: center; gap: var(--u8);
             padding: 0 var(--u12); border: var(--line) solid var(--border);
             border-radius: var(--radius); font-size: var(--meta-size);
             line-height: var(--u28); color: var(--text); cursor: pointer; outline: none; }
    .press:hover { background: var(--hover); }
    .press:focus { border-color: var(--focus); }
    .press.primary { background: var(--accent); border-color: var(--accent);
                     color: var(--on-accent); }
    .press.borderless { border-color: transparent; }
    .press.off { background: transparent; border-color: var(--border-subtle);
                 color: var(--text-disabled); cursor: default; }

    .input { display: flex; flex-direction: column; gap: var(--u4); min-width: 0; }
    /* (As wide as there is room for, where what is round it is only as
       wide as it needs.) */
    .column > .input { align-self: stretch; }
    .row > .input { flex: 1; }
    .label { font-size: var(--meta-size); line-height: var(--meta-line);
             color: var(--text-muted); }
    .box { padding: var(--u4) var(--u8); border: var(--line) solid var(--border);
           border-radius: var(--radius); background: var(--background); }
    .box.typing { border-color: var(--focus); }
    .choice { display: flex; align-items: center; gap: var(--u8); cursor: pointer;
              outline: none; }
    .choice:focus .mark { border-color: var(--focus); }
    .mark { flex: none; display: flex; align-items: center; justify-content: center;
            width: var(--u16); height: var(--u16); border: var(--line) solid var(--border);
            border-radius: var(--radius-small); background: var(--background);
            color: var(--on-accent); }
    .mark.one { border-radius: 50%; }
    .mark.on { background: var(--accent); border-color: var(--accent); }
    .mark svg { width: var(--u12); height: var(--u12); }
    .chips { display: flex; flex-wrap: wrap; gap: var(--u4); }
    .chip { padding: 0 var(--u12); border: var(--line) solid var(--border);
            border-radius: var(--u12); font-size: var(--meta-size); line-height: var(--u24);
            cursor: pointer; outline: none; }
    .chip:focus { border-color: var(--focus); }
    .chip.on { background: var(--accent); border-color: var(--accent);
               color: var(--on-accent); }
    .slides { display: flex; align-items: center; gap: var(--u12); }
    .slides > :first-child { flex: 1; min-width: 0; }

    .table { max-width: 100%; overflow-x: scroll; }
    .table table { border-spacing: 0; border: var(--line) solid var(--border);
                   border-radius: var(--radius); }
    .table td, .table th { padding: var(--u2) var(--u8); text-align: left;
                           border-right: var(--line) solid var(--border-subtle);
                           border-bottom: var(--line) solid var(--border-subtle); }
    .table tr > :last-child { border-right: none; }
    .table tbody tr:last-child > td { border-bottom: none; }
    .table th { font-weight: 600; }
    .table .end { text-align: right; }
    .code { padding: var(--u8); border-radius: var(--radius); background: var(--code);
            font-size: var(--meta-size); line-height: var(--meta-line); white-space: pre;
            overflow-x: scroll; }
    .diff { border: var(--line) solid var(--border-subtle); border-radius: var(--radius);
            font-size: var(--meta-size); line-height: var(--meta-line);
            overflow-x: scroll; }
    .line { min-height: var(--meta-line); padding: 0 var(--u8); white-space: pre; }
    .line.added { background: var(--diff-added-surface); color: var(--diff-added-text); }
    .line.removed { background: var(--diff-removed-surface);
                    color: var(--diff-removed-text); }
    .line.about { color: var(--text-muted); }
"}
