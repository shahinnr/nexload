// What the user drops onto the window: links, text with links, or text files with links.

/** Lists of links are small. Anything else was dropped by mistake. */
const LARGEST = 10 << 20

export async function droppedText(data: DataTransfer): Promise<string> {
  // The browser empties it as soon as this function waits for something.
  const files = [...data.files]
  const links = data.getData('text/uri-list')
  const text = data.getData('text/plain')
  // Several selected links arrive as one link and as a text with all of them.
  const dropped = text.includes(links.trim()) ? text : `${links}\n${text}`
  const lists = files.filter((f) => /\.(txt|csv|md)$/i.test(f.name) && f.size <= LARGEST)
  return [dropped, ...(await Promise.all(lists.map((file) => file.text())))].join('\n').trim()
}
