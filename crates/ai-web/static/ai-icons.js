// @ts-check
// The icons 6529 AI needs that the validator's icons.js lacks, in the same
// form: 24 x 24, [tag, attributes, children?], drawn by page.js's icon().

/** @typedef {[string, Record<string, string>, IconPart[]?]} IconPart */

/** @type {Record<string, IconPart[]>} */
export const AI_ICONS = {
  chat: [["path", { d: "M5 5.5h14a1.5 1.5 0 0 1 1.5 1.5v8.5a1.5 1.5 0 0 1-1.5 1.5h-7.5l-4.5 3.5v-3.5H5a1.5 1.5 0 0 1-1.5-1.5V7A1.5 1.5 0 0 1 5 5.5z", fill: "none", stroke: "currentColor", "stroke-width": "1.8", "stroke-linejoin": "round" }]],
  image: [
    ["rect", { x: "3.5", y: "4.5", width: "17", height: "15", rx: "2", fill: "none", stroke: "currentColor", "stroke-width": "1.8" }],
    ["circle", { cx: "9", cy: "9.5", r: "1.7", fill: "currentColor" }],
    ["path", { d: "M4 17l5-5 4 4 2.5-2.5L20 18", fill: "none", stroke: "currentColor", "stroke-width": "1.8", "stroke-linecap": "round", "stroke-linejoin": "round" }],
  ],
  mic: [
    ["rect", { x: "9", y: "3.5", width: "6", height: "11", rx: "3", fill: "none", stroke: "currentColor", "stroke-width": "1.8" }],
    ["path", { d: "M5.5 11.5a6.5 6.5 0 0 0 13 0M12 18v2.5", fill: "none", stroke: "currentColor", "stroke-width": "1.8", "stroke-linecap": "round" }],
  ],
  edit: [["path", { d: "M4.5 19.5h4l10-10-4-4-10 10v4zM13 7l4 4", fill: "none", stroke: "currentColor", "stroke-width": "1.8", "stroke-linecap": "round", "stroke-linejoin": "round" }]],
  close: [["path", { d: "M6.5 6.5l11 11M17.5 6.5l-11 11", fill: "none", stroke: "currentColor", "stroke-width": "1.9", "stroke-linecap": "round" }]],
  speaker: [
    ["path", { d: "M4.5 9.5h3l4.5-4v13l-4.5-4h-3z", fill: "none", stroke: "currentColor", "stroke-width": "1.8", "stroke-linejoin": "round" }],
    ["path", { d: "M15.5 9a4 4 0 0 1 0 6M18 6.5a7.5 7.5 0 0 1 0 11", fill: "none", stroke: "currentColor", "stroke-width": "1.8", "stroke-linecap": "round" }],
  ],
  clip: [["path", { d: "M19.5 11.5l-7.6 7.6a4.9 4.9 0 0 1-6.9-6.9l8.3-8.3a3.2 3.2 0 0 1 4.6 4.6l-8.3 8.3a1.6 1.6 0 0 1-2.3-2.3l7.6-7.6", fill: "none", stroke: "currentColor", "stroke-width": "1.8", "stroke-linecap": "round", "stroke-linejoin": "round" }]],
};
