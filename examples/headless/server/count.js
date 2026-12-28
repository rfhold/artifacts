export default function count(_ctx, { text }) {
  return { words: (text.match(/\S+/g) ?? []).length }
}
