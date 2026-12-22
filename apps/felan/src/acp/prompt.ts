import { RequestError, type ContentBlock, type EmbeddedResourceResource, type ResourceLink } from '@agentclientprotocol/sdk/unstable';
import { validateBase64, type PromptAttachment } from '@felan-ai/session-protocol';

const MAX_PROMPT_BLOCKS = 128;
const MAX_PROMPT_SERIALIZED_BYTES = 512 * 1024;
const MAX_PROMPT_BLOCK_BYTES = 64 * 1024;
const MAX_PROMPT_BYTES = 256 * 1024;
const MAX_RESOURCE_FIELD_BYTES = 16 * 1024;
// Leave space for text and metadata in the daemon's 3 MiB message projection.
const MAX_PROMPT_IMAGE_BASE64_BYTES = 2 * 1024 * 1024;
const MAX_INPUT_IMAGE_BASE64_BYTES = 32 * 1024 * 1024;

type PromptImage = Extract<PromptAttachment, { type: 'image' }>;

interface PromptTextPart {
  readonly text: string;
  readonly expanded?: string;
}

export interface PreparedAcpPrompt {
  readonly text: string;
  readonly attachments?: PromptAttachment[];
}

export async function prepareAcpPrompt(content: readonly ContentBlock[]): Promise<PreparedAcpPrompt> {
  if (content.length > MAX_PROMPT_BLOCKS) {
    throw RequestError.invalidParams({ maxBlocks: MAX_PROMPT_BLOCKS }, 'Prompt contains too many content blocks');
  }

  const modelParts: PromptTextPart[] = [];
  const images: PromptImage[] = [];
  let totalImageBytes = 0;
  for (const part of content) {
    if (part.type === 'text') {
      assertBoundedText(part.text, MAX_PROMPT_BLOCK_BYTES, 'Prompt text block');
      assertNoNul(part.text, 'Prompt text block');
      modelParts.push({ text: part.text });
    } else if (part.type === 'resource_link') {
      modelParts.push({ text: formatResourceLink(part) });
    } else if (part.type === 'resource') {
      modelParts.push(formatEmbeddedResource(part.resource));
    } else if (part.type === 'image') {
      totalImageBytes += part.data.length;
      if (totalImageBytes > MAX_INPUT_IMAGE_BASE64_BYTES) {
        throw RequestError.invalidParams(
          { maxBytes: MAX_INPUT_IMAGE_BASE64_BYTES },
          'Prompt images exceed the maximum input base64 size',
        );
      }
      images.push(imageAttachment(part));
    } else {
      throw RequestError.invalidParams({ contentType: part.type }, `Unsupported prompt content type: ${part.type}`);
    }
  }

  let serialized: string;
  try {
    serialized = JSON.stringify(content.map(part => part.type === 'image' ? { ...part, data: '' }
      : part.type === 'resource' ? { ...part, resource: { ...part.resource, text: '' } } : part));
  } catch {
    throw RequestError.invalidParams(undefined, 'Prompt content must be serializable');
  }
  assertBoundedText(serialized, MAX_PROMPT_SERIALIZED_BYTES, 'Prompt payload');

  const text = preparePromptText(modelParts);
  if (!text && images.length === 0) {
    throw RequestError.invalidParams(undefined, 'Prompt must contain text, a resource or an image');
  }
  return { text, ...(images.length === 0 ? {} : { attachments: await fitPromptImages(images, totalImageBytes) }) };
}

function preparePromptText(parts: readonly PromptTextPart[]): string {
  const baseline = parts.map(({ text }) => text).join('\n').trim();
  const bytes = parts.reduce((total, { text }) => total + Buffer.byteLength(text), 0);
  let remaining = MAX_PROMPT_BYTES - Math.max(bytes, Buffer.byteLength(baseline));
  if (remaining < 0) throw RequestError.invalidParams({ maxBytes: MAX_PROMPT_BYTES }, 'Prompt exceeds the maximum encoded size');
  // Reserve space for user text and every file link before spending it on inline file contents.
  return parts.map(({ text, expanded }) => {
    if (expanded === undefined) return text;
    const extra = Buffer.byteLength(expanded) - Buffer.byteLength(text);
    if (extra > remaining) return text;
    remaining -= extra;
    return expanded;
  }).join('\n').trim();
}

async function fitPromptImages(images: PromptImage[], totalBytes: number): Promise<PromptImage[]> {
  if (totalBytes <= MAX_PROMPT_IMAGE_BASE64_BYTES) return images;
  const { resizeImage } = await import('@felan-ai/agent-core');
  const bySize = images.map((image, index) => ({ image, index })).sort((a, b) => a.image.data.length - b.image.data.length);
  let remaining = MAX_PROMPT_IMAGE_BASE64_BYTES;
  for (const [position, { image, index }] of bySize.entries()) {
    const maxBytes = Math.floor(remaining / (bySize.length - position));
    if (image.data.length <= maxBytes) {
      remaining -= image.data.length;
      continue;
    }
    const resized = await resizeImage(Buffer.from(image.data, 'base64'), image.mimeType, { maxBytes });
    if (!resized || resized.data.length > maxBytes) {
      throw RequestError.invalidParams({ maxBytes }, `Prompt image ${index + 1} could not be resized to fit the base64 budget`);
    }
    images[index] = imageAttachment(resized);
    remaining -= resized.data.length;
  }
  return images;
}

function imageAttachment({ mimeType, data }: { mimeType: string; data: string }): PromptImage {
  if (mimeType !== 'image/png' && mimeType !== 'image/jpeg' && mimeType !== 'image/gif' && mimeType !== 'image/webp') {
    throw RequestError.invalidParams(undefined, 'Unsupported prompt image MIME type; expected image/png, image/jpeg, image/gif or image/webp');
  }
  if (!data) throw RequestError.invalidParams(undefined, 'Unsupported prompt image: base64 data must not be empty');
  try {
    validateBase64(data);
  } catch {
    throw RequestError.invalidParams(undefined, 'Invalid base64 data for prompt image');
  }
  return { type: 'image', mimeType, data };
}

function formatResourceLink({ name, uri, description, title, mimeType }: ResourceLink): string {
  boundedResourceField(name, 'Resource name');
  boundedResourceField(uri, 'Resource URI');
  if (description != null) boundedResourceField(description, 'Resource description');
  if (title != null) boundedResourceField(title, 'Resource title');
  if (mimeType != null) boundedResourceField(mimeType, 'Resource MIME type');
  return [
    `Resource link: ${name}`,
    `URI: ${uri}`,
    ...(description == null ? [] : [`Description: ${description}`]),
  ].join('\n');
}

function formatEmbeddedResource(resource: EmbeddedResourceResource): PromptTextPart {
  if ('blob' in resource) throw RequestError.invalidParams(undefined, 'Unsupported prompt resource: embedded blobs are not supported');
  boundedResourceField(resource.uri, 'Embedded resource URI');
  const uri = resource.uri.replace(/[\n\r\v\f\u0085\u2028\u2029]/gu, encodeURIComponent);
  const link = /^file:/iu.test(uri) ? `Resource link: ${uri} (agent can read this file)` : undefined;
  if (resource.text.length > MAX_PROMPT_BLOCK_BYTES || Buffer.byteLength(resource.text) > MAX_PROMPT_BLOCK_BYTES) {
    if (link !== undefined) return { text: link };
    throw RequestError.invalidParams({ maxBytes: MAX_PROMPT_BLOCK_BYTES }, 'Embedded resource text exceeds the maximum encoded size');
  }
  assertNoNul(resource.text, 'Embedded resource text');
  let fenceLength = 3;
  for (const [run] of resource.text.matchAll(/`+/gu)) fenceLength = Math.max(fenceLength, run!.length + 1);
  const fence = '`'.repeat(fenceLength);
  const text = `Embedded resource: ${uri}\n${fence}\n${resource.text}\n${fence}`;
  return link !== undefined && Buffer.byteLength(link) < Buffer.byteLength(text) ? { text: link, expanded: text } : { text };
}

function boundedResourceField(value: string, label: string): void {
  assertNoNul(value, label);
  assertBoundedText(value, MAX_RESOURCE_FIELD_BYTES, label);
}

function assertNoNul(value: string, label: string): void {
  if (value.includes('\0')) {
    throw RequestError.invalidParams(undefined, `${label} must not contain NUL bytes`);
  }
}

function assertBoundedText(value: string, maxBytes: number, label: string): void {
  if (Buffer.byteLength(value) > maxBytes) {
    throw RequestError.invalidParams({ maxBytes }, `${label} exceeds the maximum encoded size`);
  }
}
