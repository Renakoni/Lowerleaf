// Runs in an isolated world on the user's Projects page or the chosen editor.
// Read the displayed rows and use the same file pickers as a manual upload.
async (op, args) => {
    if (location.origin !== 'https://www.overleaf.com') throw new Error('Unexpected site')
    const current = location.pathname.match(/^\/project\/([a-f0-9]{24})\/?$/)?.[1]
    if (!current && !/^\/project\/?$/.test(location.pathname)) throw new Error('Unexpected page')
    const visible = e => e && e.getClientRects().length
    const find = (query, root = document) => [...root.querySelectorAll(query)].find(visible)
    const waitFor = (read, limit = 20000) => new Promise((resolve, reject) => {
        const watch = new MutationObserver(check)
        const timer = setTimeout(() => { watch.disconnect(); reject(new Error('Timeout')) }, limit)
        function check() {
            const item = read()
            if (!item) return
            clearTimeout(timer)
            watch.disconnect()
            resolve(item)
        }
        watch.observe(document, {childList:true, subtree:true, attributes:true})
        check()
    })

    if (op === 'logout') {
        // Use the same logout form as the account menu. The site supplies and
        // submits every field, including its own session protection.
        await waitFor(() => document.querySelector('.project-dash-table, .project-list-welcome-wrapper'))
        const nav = find('.navbar-main .navbar-toggler')
        if (nav?.getAttribute('aria-expanded') === 'false') nav.click()
        const menu = await waitFor(() => find('.nav-item-account button.dropdown-toggle'))
        if (menu.getAttribute('aria-expanded') !== 'true') menu.click()
        const form = await waitFor(() => document.getElementById('logOutForm'))
        if (form.method !== 'post' || form.action !== location.origin + '/logout') throw new Error('Unexpected form')
        form.requestSubmit()
        return true
    }
    if (op === 'list' || op === 'account') {
        const table = await waitFor(() => document.querySelector('.project-dash-table, .project-list-welcome-wrapper'))
        const account = {signed_in:true, name:'', email:''}
        try {
            const user = JSON.parse(document.querySelector('meta[name="ol-user"]')?.content)
            account.name = [user.first_name, user.last_name].filter(Boolean).join(' ').trim()
            account.email = user.email || ''
        } catch { /* The project list also works without a display name. */ }
        const rows = []
        if (op === 'account' || table.matches('.project-list-welcome-wrapper')) return {account, rows}
        // The dashboard initially renders at most one page of its in-memory list.
        await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)))
        const more = find('.project-list-load-more-button')
        if (more) {
            const all = find('button.btn-inline-link',more.parentElement)
            if (!all) throw new Error('Incomplete list')
            all.click()
            await waitFor(() => !more.isConnected)
        }
        for (const link of document.querySelectorAll('tr .dash-cell-name a')) {
            const id = link.pathname.match(/^\/project\/([a-f0-9]{24})\/?$/)?.[1]
            if (!id || link.origin !== location.origin) continue
            const row = link.closest('tr')
            const text = query => row.querySelector(query)?.innerText.trim() || ''
            rows.push({id, name:link.textContent.trim(), owner:text('.dash-cell-owner'), modified:text('.dash-cell-date')})
        }
        return {account, rows}
    }
    if (op === 'created') {
        if (!current) return null
        const name = await waitFor(() => find('#project-title-options'))
        if (name.innerText.split('\n')[0].trim() !== args) throw new Error('Wrong project')
        return current
    }
    // Uploading an existing *folder* replaces the entire folder on Overleaf.
    // Instead choose its own Upload menu and submit leaf files only.
    const treeRoot = () => find('.file-tree-list[role=tree]')
    const child = (tree,name) => [...tree.querySelectorAll(':scope > div > li[role=treeitem]')]
        .find(row => row.getAttribute('aria-label') === name)
    const isFolder = row => !!row?.querySelector('[data-file-type=folder]')

    async function menu(folder, command) {
        let add
        if (folder) {
            if (folder.getAttribute('aria-selected') !== 'true') folder.querySelector('.item-name').click()
            add = await waitFor(() => find('.entity-menu-toggle',folder))
        } else {
            treeRoot().closest('.file-tree-inner').click()
            await waitFor(() => !treeRoot().querySelector('[aria-selected=true]'))
            add = find('#file-tree-add-dropdown-btn')
        }
        if (add.getAttribute('aria-expanded') !== 'true') add.click()
        const option = await waitFor(() => [...document.querySelectorAll('.dropdown-item')].find(e =>
            visible(e) && command.test(e.innerText.trim())))
        option.click()
    }

    async function folderFor(path) {
        let tree = treeRoot()
        let folder = null
        for (const name of path) {
            let row = child(tree,name)
            if (!row) {
                await menu(folder,/^(New folder|新建文件夹)$/i)
                const input = await waitFor(() => find('[role=dialog] #folder-name'))
                Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(input,name)
                input.dispatchEvent(new Event('input',{bubbles:true}))
                const create = await waitFor(() => find('[role=dialog] button.btn-primary:not(:disabled)'))
                create.click()
                row = await waitFor(() => child(tree,name))
            }
            if (!isFolder(row)) throw new Error('Directory conflict')
            if (row.getAttribute('aria-expanded') !== 'true') row.querySelector('.item-name').click()
            tree = await waitFor(() => row.nextElementSibling?.matches('ul[role=tree]') && row.nextElementSibling)
            folder = row
        }
        return {folder,tree}
    }

    const filePicker = () => document.querySelector('[role=dialog] input.uppy-Dashboard-input:not([webkitdirectory])')

    if (op === 'create' && !current) {
        const add = await waitFor(() => find('.new-project-button, #create-new-project-dropdown-button'))
        if (add.getAttribute('aria-expanded') !== 'true') add.click()
        const option = await waitFor(() => [...document.querySelectorAll('.dropdown-item')].find(e =>
            visible(e) && /\.zip/i.test(e.innerText)))
        option.click()
        const input = await waitFor(filePicker)
        if (!input.accept.includes('.zip')) throw new Error('Unexpected form')
        return input
    }

    if (!current || current !== args.id) throw new Error('Wrong project')
    if (op === 'editor') {
        // The initial document load resets the file tree's selection. A
        // visible tree alone is too early to choose an upload directory.
        await waitFor(() => find('.cm-editor, .ProseMirror'))
        if (!treeRoot()) {
            const tab = await waitFor(() => find('#ide-rail-tabs-tab-file-tree'))
            if (tab.getAttribute('aria-selected') !== 'true') tab.click()
            await waitFor(treeRoot)
        }
        return treeRoot().querySelector('li[aria-selected=true]')?.getAttribute('aria-label') || ''
    }
    if (op === 'uploaded') {
        if (!window.lowerleafResult) throw new Error('Missing upload')
        await window.lowerleafResult
        delete window.lowerleafResult
        return true
    }
    if (op !== 'update') throw new Error('Unknown operation')
    const files = args.files
    const {folder,tree} = await folderFor(args.folder)
    if (files.some(f => isFolder(child(tree,f)))) throw new Error('File conflict')
    const creating = files.every(f => !child(tree,f))
    await menu(folder,/^(Upload|上传)$/i)
    const input = await waitFor(filePicker)
    const modal = input.closest('[role=dialog]')
    const selected = treeRoot().querySelector('li[aria-selected=true]')
    if (selected !== folder) throw new Error('Upload folder changed')
    if (!input.multiple || input.accept) throw new Error('Unexpected file picker')
    // Attach before selecting files. Small uploads may finish in one render.
    window.lowerleafResult = track()
    return input

    async function track() {
        const done = () => modal.querySelector('.uppy-StatusBar.is-complete') || !modal.isConnected
        let result = await waitFor(() => find('.modal-new-file-body-conflict',modal) || done(),50000)
        if (result.classList?.contains('modal-new-file-body-conflict')) {
            const conflict = result
            const names = [...conflict.querySelectorAll('li strong')].map(e => e.textContent)
            if (!names.length || names.some(n => !files.includes(n) || isFolder(child(tree,n))) ||
                /folder|文件夹/i.test(conflict.querySelector('p').textContent)) throw new Error('Unsafe overwrite')
            // Lowerleaf already showed this file list and obtained confirmation.
            conflict.querySelector('button.btn-danger').click()
            result = await waitFor(done,50000)
        }
        // An immediate upload of only new files can unmount the progress
        // bar in the same render. Require the new entries in this folder.
        if (result === true && !(creating && files.every(f => child(tree,f)))) {
            throw new Error('Upload interrupted')
        }
        await waitFor(() => !modal.isConnected)
    }
}
