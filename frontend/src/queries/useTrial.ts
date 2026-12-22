import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { trialApi } from "../api/webapp";
import { useWebAppAuth } from "../hooks/useWebAppAuth";

export function useTrialOptionsQuery() {
  const { auth, ready } = useWebAppAuth();

  return useQuery({
    queryKey: ["trial-options", auth?.session_token, auth?.init_data],
    queryFn: () => trialApi.getTrialOptions({ ...auth! }),
    enabled: ready && auth != null,
  });
}

export function useTrialClaimMutation() {
  const { auth } = useWebAppAuth();
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (panelCode: number) => trialApi.claimTrial({ ...auth!, panel_code: panelCode }),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: ["trial-options"] });
      void queryClient.invalidateQueries({ queryKey: ["services"] });
    },
  });
}
