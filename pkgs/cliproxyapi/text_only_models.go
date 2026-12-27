package executor

import (
	"os"
	"slices"
	"strconv"
	"strings"

	"github.com/tidwall/gjson"
)

const (
	omittedImageText    = "An image was left out here because this model cannot see images. An agent whose model sees images can look at the file."
	omittedDocumentText = "A document was left out here because this model cannot read document blocks. Extract its text with a tool, or render its pages to images for an agent whose model sees images."
)

var (
	hetznerModels       = strings.Fields(os.Getenv("CLAUDE_GATEWAY_HETZNER_MODELS"))
	hetznerVisionModels = strings.Fields(os.Getenv("CLAUDE_GATEWAY_HETZNER_VISION_MODELS"))
)

// replaceUnreadableBlocks puts a fixed text in place of every image and document block that a Hetzner model cannot read,
// since the upstream refuses each request whose history holds one. The body for any other model is returned as it is.
func replaceUnreadableBlocks(body []byte, baseModel string) []byte {
	if !slices.Contains(hetznerModels, baseModel) {
		return body
	}

	texts := map[string]string{"document": omittedDocumentText}

	if !slices.Contains(hetznerVisionModels, baseModel) {
		texts["image"] = omittedImageText
	}

	var out []byte
	var copied int
	var scan func(content gjson.Result)

	scan = func(content gjson.Result) {
		if !content.IsArray() {
			return
		}

		content.ForEach(func(_, block gjson.Result) bool {
			kind := block.Get("type").String()

			if kind == "tool_result" {
				scan(block.Get("content"))
				return true
			}

			text, unreadable := texts[kind]
			if !unreadable {
				return true
			}

			out = append(out, body[copied:block.Index]...)
			out = append(out, `{"type":"text","text":`+strconv.Quote(text)...)

			if cacheControl := block.Get("cache_control"); cacheControl.Exists() {
				out = append(out, `,"cache_control":`+cacheControl.Raw...)
			}
			out = append(out, '}')
			copied = block.Index + len(block.Raw)

			return true
		})
	}
	gjson.GetBytes(body, "messages").ForEach(func(_, message gjson.Result) bool {
		scan(message.Get("content"))
		return true
	})

	if copied == 0 {
		return body
	}

	return append(out, body[copied:]...)
}
