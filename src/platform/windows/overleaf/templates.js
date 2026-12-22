async (op, args) => {
  if (location.origin !== 'https://www.overleaf.com' ||
      !location.pathname.startsWith('/latex/templates')) throw Error()

  // The gallery ships the catalog and search configuration in the HTML.
  // Wait only for that document, not its scripts or thumbnail downloads.
  if (document.readyState === 'loading') {
    await new Promise(resolve => document.addEventListener('DOMContentLoaded', resolve, {once: true}))
  }
  if (op === 'template') {
    if (location.pathname !== args.path) throw Error()
    const link = document.querySelector('a[href^="/project/new/template/"]')
    if (!link) throw Error()
    const url = new URL(link.href)
    if (url.origin !== location.origin || !/^\/project\/new\/template\/\d+$/.test(url.pathname)) throw Error()
    return {
      url: url.href,
      main: url.searchParams.get('mainFile') || '',
      engine: url.searchParams.get('latexEngine') || '',
    }
  }

  const rows = []
  const seen = new Set()
  const add = (url, title, author, description, preview) => {
    const {origin, pathname: path} = new URL(url, location.href)
    if (!title || origin !== location.origin || seen.has(path) ||
        !/^\/latex\/templates\/(?!tagged\/)[^/]+\/[a-z]{12}$/.test(path)) return
    seen.add(path)
    rows.push({path, title, author: author || '', description: description || '', preview})
  }
  if (args.query) {
    // Use the same public gallery index as Overleaf. Search configuration
    // stays in the page and no account cookies go to the search service.
    const config = document.querySelector('meta[name="ol-algolia"]')
    const {appId, apiKey, indexes} = JSON.parse(config.content)
    if (!/^[a-z0-9]+$/i.test(appId) || !indexes.gallery) throw Error()
    const response = await fetch(`https://${appId}-dsn.algolia.net/1/indexes/${encodeURIComponent(indexes.gallery)}/query`, {
      method: 'POST', credentials: 'omit', signal: AbortSignal.timeout(25000),
      headers: {'x-algolia-application-id': appId, 'x-algolia-api-key': apiKey, 'content-type': 'application/json'},
      body: JSON.stringify({
        query: args.query, page: args.page - 1, hitsPerPage: 24,
        attributesToRetrieve: ['url', 'title', 'author', 'description'],
        attributesToHighlight: [], attributesToSnippet: [],
      }),
    })
    if (!response.ok) throw Error()
    const {hits, nbPages} = await response.json()
    for (const item of hits) add(item.url, item.title, item.author, item.description)
    return {rows, next: args.page < nbPages}
  }

  for (const block of document.querySelectorAll('.gallery-thumbnail')) {
    const link = block.querySelector('a[href]')
    const text = selector => block.querySelector(selector)?.textContent.replace(/\s+/g, ' ').trim()
    if (link) add(link.href, text('.caption-title'), text('.author-name'), text('.caption-description'),
      block.querySelector('.thumbnail img')?.src)
  }
  if (!rows.length) throw Error()
  const next = [...document.querySelectorAll('.pagination a')].some(a =>
    a.pathname.endsWith('/page/' + (args.page + 1)))
  return {rows, next}
}
