# The Hetzner Inference API as the gateway reaches it: its base URL and the models it serves,
# each with Hetzner's list prices in EUR per million tokens and the effort levels it supports.
# `vision = true` marks a model that sees images; one without it is text-only. No model here reads document blocks.
{
  baseUrl = "https://inference.hetzner.com";
  models = {
    "zai-org/GLM-5.3" = { input = 0.63; cachedInput = 0.158; output = 2.52; efforts = [ "low" "high" "max" ]; };
    "zai-org/GLM-5.3-Flash" = { input = 0.10; cachedInput = 0.025; output = 0.40; efforts = [ "low" "high" "max" ]; vision = true; };
    "Aleph-Alpha/Bienenelfe-1" = { input = 0.07; cachedInput = 0.018; output = 0.28; efforts = [ "none" "minimal" "low" "medium" "high" "xhigh" "max" ]; };
    "Qwen/Qwen4-35B-A3B" = { input = 0.055; cachedInput = 0.010; output = 0.33; efforts = [ "none" "low" "high" "xhigh" ]; vision = true; };
  };
}
