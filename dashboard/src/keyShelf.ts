const DATABASE = 'resolute'
const SHELF = 'keys'

function opened(refused: string): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    let asked: IDBOpenDBRequest
    try {
      asked = window.indexedDB.open(DATABASE, 1)
    } catch {
      reject(new Error(refused))
      return
    }
    asked.onupgradeneeded = () => asked.result.createObjectStore(SHELF)
    asked.onsuccess = () => resolve(asked.result)
    asked.onerror = () => reject(new Error(refused))
  })
}

export function onTheShelf<T>(mode: IDBTransactionMode, work: (shelf: IDBObjectStore) => IDBRequest | null, refused: string): Promise<T | undefined> {
  return opened(refused).then(
    (database) =>
      new Promise<T | undefined>((resolve, reject) => {
        const moving = database.transaction(SHELF, mode)
        const asked = work(moving.objectStore(SHELF))
        moving.oncomplete = () => {
          database.close()
          resolve(asked === null ? undefined : (asked.result as T | undefined))
        }
        moving.onerror = moving.onabort = () => {
          database.close()
          reject(new Error(refused))
        }
      }),
  )
}
