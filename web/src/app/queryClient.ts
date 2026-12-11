import { QueryClient } from '@tanstack/react-query'
import { ApiError } from '../lib/api/client'

function isRetryable(error: unknown): boolean {
  if (error instanceof ApiError) {
    if (error.status === 404 || error.status === 409 || error.status === 400) return false
    return error.status === 0 || error.status >= 500
  }
  return true
}

export const queryClient = new QueryClient({
  defaultOptions: {
    queries: {
      staleTime: 1500,
      retry: (failureCount, error) => failureCount < 1 && isRetryable(error),
      refetchOnWindowFocus: false,
    },
  },
})
