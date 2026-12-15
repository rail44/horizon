//! The agent view's sheet: the conversation's column and what is in it, the
//! composer, and what is offered over it.

horizon_ui::css_module! {"
    .agent { display: flex; flex-direction: column; height: 100%; min-width: 240px;
             outline: none; background: var(--background); color: var(--text);
             font-family: var(--font-family); font-size: var(--body-size);
             line-height: var(--body-line);
        .column { flex: 1; min-height: 0; overflow-y: scroll;
                  padding: var(--u24) var(--u8) var(--u32) var(--u8); }
        .unit { padding-bottom: var(--u8); }
        .user { margin-left: auto; width: fit-content; max-width: 80%;
                white-space: pre-wrap; }
        .user.muted { color: var(--text-muted); }
        .turn { display: flex; flex-direction: column; gap: var(--u4); }
        .notice { padding: 0 var(--u8); }
        .task { padding: 0 var(--u8); font-size: var(--meta-size);
                line-height: var(--meta-line); color: var(--text-muted); }
        .footer { display: flex; flex-direction: column; gap: var(--u8); }
        .unstarted { display: flex; flex-direction: column; align-items: center;
                     gap: var(--u12); padding: var(--u32) var(--u8);
                     color: var(--text-muted); }
        .plan { padding: 0 var(--u8) var(--u8) var(--u8); display: flex; flex-direction: column; gap: var(--u4);
                font-size: var(--meta-size); line-height: var(--meta-line); }
        .plan-line { display: flex; align-items: center; gap: var(--u8); cursor: pointer;
                     color: var(--text-muted); }
        .plan-items { display: flex; flex-direction: column; gap: var(--u2);
                      margin-left: var(--u8); padding-left: var(--u16);
                      border-left: var(--line) solid var(--border); }
        .plan-done { color: var(--text-muted); text-decoration: line-through; }
        .usage.full { color: var(--warning); }
        .line { display: flex; align-items: center; gap: var(--u8); }
        .spacer { flex: 1; min-width: 0; }
        .receipt { display: flex; flex-direction: column; gap: var(--u4); }
        .receipt-line { display: flex; align-items: center; gap: var(--u8); cursor: pointer;
                        font-size: var(--meta-size); line-height: var(--meta-line);
                        color: var(--text-muted); }
        .calls { display: flex; flex-direction: column; gap: var(--u4);
                 margin-left: var(--u8); padding-left: var(--u16);
                 border-left: var(--line) solid var(--border); }
        .call { display: flex; flex-direction: column; gap: var(--u4); }
        .call-row { display: flex; align-items: center; gap: var(--u8);
                    font-size: var(--meta-size); line-height: var(--meta-line); }
        .call-row.opens { cursor: pointer; }
        .dot-cell { flex: none; width: var(--u16); display: flex; align-items: center;
                    justify-content: center; }
        .dot { width: var(--u8); height: var(--u8); border-radius: var(--u4);
               background: var(--text-muted); }
        .dot.failed { background: var(--danger); }
        .dot.running { background: var(--accent); }
        .dot.denied { background: var(--warning); }
        .dot.unfinished { background: none; border: var(--line) solid var(--text-muted); }
        .target { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis;
                  white-space: nowrap; }
        .mono { font-size: var(--meta-size); line-height: var(--meta-line);
                min-height: var(--meta-line); white-space: pre; }
        .diff-line { display: flex; color: var(--text-muted); }
        .diff-line.added { background: var(--diff-added-surface);
                           color: var(--diff-added-text); }
        .diff-line.removed { background: var(--diff-removed-surface);
                             color: var(--diff-removed-text); }
        .mark { flex: none; width: var(--u16); }
        .output { overflow-x: scroll; color: var(--text-muted); }
        .more { font-size: var(--micro-size); line-height: var(--micro-line);
                color: var(--text-muted); }
        .live { font-size: var(--meta-size); line-height: var(--meta-line); }
        .now { flex: 1; min-width: 0; display: flex; align-items: center; }
        .approval { flex: 1; min-width: 0; display: flex; flex-wrap: wrap; align-items: center;
                    gap: var(--u8); font-size: var(--meta-size); line-height: var(--meta-line); }
        .reason { flex: 1; min-width: 0; }
        .asked { flex-basis: 100%; display: flex; flex-direction: column; gap: var(--u2);
                 white-space: pre-wrap; overflow-wrap: anywhere; }
        .where { color: var(--text-muted); }
        .end { display: flex; justify-content: flex-end; align-items: baseline;
               gap: var(--u8); font-size: var(--meta-size); line-height: var(--meta-line);
               color: var(--text-muted); }
        .thinking { display: flex; font-size: var(--micro-size);
                    line-height: var(--micro-line); color: var(--text-muted); }
        .thinking .d { animation: thinking 1.2s linear infinite; }
        .thinking .d1 { animation-delay: -0.8s; }
        .thinking .d2 { animation-delay: -0.4s; }
        .composer { flex: none; position: relative; padding: 0 var(--u8) var(--u12) var(--u8); }
        .slash-commands { position: absolute; z-index: 60; left: var(--u8); right: var(--u8);
                          bottom: 100%; margin-bottom: var(--u4); display: flex;
                          flex-direction: column; max-height: calc(var(--u32) * 8); }
        .box { display: flex; flex-direction: column; gap: var(--u4);
               padding: var(--u8) var(--u16); border: var(--line) solid var(--border);
               border-radius: var(--radius); }
        .field { padding: 6px var(--u12); }
        .hints { display: flex; align-items: center; gap: var(--u4);
                 font-size: var(--micro-size); line-height: var(--micro-line);
                 color: var(--text-muted); }
        .model { cursor: pointer; }
        .attachments { display: flex; flex-wrap: wrap; align-items: flex-end; gap: var(--u4);
                       font-size: var(--meta-size); line-height: var(--meta-line); }
        .box > .attachments { padding: 0 var(--u12); }
        .user > .attachments { margin-bottom: var(--u4); }
        .attachment { display: flex; align-items: center; gap: var(--u4);
                      padding: 0 var(--u8); border: var(--line) solid var(--border);
                      border-radius: var(--radius); }
        .attachment .remove { color: var(--text-muted); cursor: pointer; }
        .thumb.inline, .attachment.inline { display: inline-flex; vertical-align: middle; }
        .opened { cursor: pointer; }
        .call-pictures { padding: var(--u4) 0 var(--u4) var(--u24); }
        .thumb { position: relative; display: flex; cursor: pointer; }
        .thumb img { height: calc(var(--u32) * 1.5); border-radius: var(--radius);
                     border: var(--line) solid var(--border); }
        .thumb .remove { position: absolute; top: var(--u2); right: var(--u2);
                         padding: 0 var(--u4); border-radius: var(--radius);
                         background: var(--background); color: var(--text-muted);
                         cursor: pointer; }
        .link-target { position: absolute; z-index: 50; left: var(--u8); bottom: 100%;
                       max-width: 90%; padding: 0 var(--u8); font-size: var(--micro-size);
                       line-height: var(--micro-line); color: var(--text-muted);
                       background: var(--background); border: var(--line) solid var(--border);
                       border-radius: var(--radius); overflow: hidden;
                       text-overflow: ellipsis; white-space: nowrap; }
        .refused { padding: 0 var(--u12); font-size: var(--meta-size);
                   line-height: var(--meta-line); color: var(--warning); }
        .usage { white-space: nowrap; }
    }
    @keyframes thinking { from { opacity: 1; } to { opacity: 0.25; } }
"}
