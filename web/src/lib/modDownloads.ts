import { api } from './api/endpoints'
import type { ModDownloadJob } from './api/types'

const POLL_INTERVAL_MS = 1000
const POLL_TIMEOUT_MS = 2 * 60 * 1000

export function modJobError(job: ModDownloadJob): string {
  return job.error || job.output_tail[job.output_tail.length - 1] || '下载失败'
}

async function waitForModJob(jobId: string): Promise<ModDownloadJob> {
  const deadline = Date.now() + POLL_TIMEOUT_MS
  for (;;) {
    const job = await api.modJob(jobId)
    if (job.state === 'succeeded') return job
    if (job.state === 'failed') throw new Error(modJobError(job))
    if (Date.now() >= deadline) throw new Error('下载超时（已等待 2 分钟）')
    await new Promise((resolve) => setTimeout(resolve, POLL_INTERVAL_MS))
  }
}

/** 启动后端异步下载任务并轮询到结束；失败时抛出带 error/output_tail 的异常。 */
export async function downloadMod(id: string, enable = false, shard?: string) {
  const { job } = await api.addMod({ id, enable, shard })
  return waitForModJob(job)
}
