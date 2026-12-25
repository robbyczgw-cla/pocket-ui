/* Compile against the release loader. Read the actual FAT partition, then
 * compare every decoded pixel against the BMP's original BGR rows. */
#include <stdio.h>
#include <stdlib.h>
#include "boot-logo-file.h"
#define baseos_logo_le32 pixel_le32
#include "boot-logo-pixels.h"

static int sectors(void *ctx, uint32_t lba, uint32_t blocks, void *dst)
{
    FILE *disk = ctx;
    return !fseek(disk, (long)lba * 512, SEEK_SET) && fread(dst, 512, blocks, disk) == blocks;
}

int main(int argc, char **argv)
{
    if (argc != 4) return 1;
    FILE *disk = fopen(argv[1], "rb");
    struct baseos_logo_io io = {disk, sectors};
    static uint32_t file[1 << 20], pixels[1 << 20];
    uint32_t bytes, w = atoi(argv[2]), h = atoi(argv[3]);
    unsigned char *bmp = (unsigned char *)file;
    if (!disk || !baseos_logo_file(&io, 204800, 65536, file, sizeof file, &bytes) ||
        !baseos_logo_pixels(bmp, bytes, w, h, pixels, sizeof pixels)) return 1;
    int32_t rows = (int32_t)pixel_le32(bmp + 22);
    if (pixel_le32(bmp + 18) != w || abs(rows) != h) return 1;
    uint32_t stride = (w * 3 + 3) & ~3u;
    for (uint32_t y = 0; y < h; ++y) {
        const unsigned char *p = bmp + pixel_le32(bmp + 10) + (rows < 0 ? y : h - 1 - y) * stride;
        for (uint32_t x = 0; x < w; ++x, p += 3)
            if (pixels[y * w + x] != (0xff000000u | p[2] << 16 | p[1] << 8 | p[0])) return 1;
    }
    printf("bootlogo.bmp: %u bytes, %ux%u, all pixels match\n", bytes, w, h);
    return 0;
}
