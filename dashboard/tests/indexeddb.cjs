function fakeIndexedDB({ refuse = false, refusePut = null, refuseDelete = null } = {}) {
  const shelves = new Map()
  const later = work => setImmediate(work)
  const request = () => ({ result: undefined, onsuccess: null, onerror: null, onupgradeneeded: null })
  const database = {
    close() {},
    createObjectStore(name) {
      if (!shelves.has(name)) shelves.set(name, new Map())
    },
    transaction(name, mode) {
      const moving = { oncomplete: null, onerror: null, onabort: null }
      const shelf = shelves.get(name)
      const act = work => {
        const asked = request()
        later(() => {
          asked.result = work()
          later(() => moving.oncomplete && moving.oncomplete())
        })
        return asked
      }
      moving.objectStore = () => ({
        get: key => act(() => shelf.get(key)),
        put: (value, key) => {
          if (mode !== 'readwrite') throw new Error('ReadOnlyError')
          if (key === refusePut) {
            const asked = request()
            later(() => moving.onerror && moving.onerror())
            return asked
          }
          return act(() => (shelf.set(key, value), key))
        },
        delete: key => {
          if (mode !== 'readwrite') throw new Error('ReadOnlyError')
          if (key === refuseDelete) {
            const asked = request()
            later(() => moving.onerror && moving.onerror())
            return asked
          }
          return act(() => (shelf.delete(key), undefined))
        },
      })
      return moving
    },
  }
  let created = false
  return {
    shelves,
    open() {
      if (refuse) throw new Error('SecurityError: The operation is insecure.')
      const asked = request()
      later(() => {
        asked.result = database
        if (!created) {
          created = true
          asked.onupgradeneeded && asked.onupgradeneeded()
        }
        asked.onsuccess && asked.onsuccess()
      })
      return asked
    },
  }
}

module.exports = { fakeIndexedDB }
