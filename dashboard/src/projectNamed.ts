export type ProjectNamed = { project_path: string; project_id?: string }

export function projectNamed(id: string | null, path: string): ProjectNamed {
  return id !== null && id.length > 0 ? { project_path: path, project_id: id } : { project_path: path }
}
