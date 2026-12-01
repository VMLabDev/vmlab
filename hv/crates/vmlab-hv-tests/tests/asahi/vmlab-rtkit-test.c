// SPDX-License-Identifier: MIT
/*
 * The Linux driver of the test coprocessor of vmlab-hv's Apple M1 machine
 * (phase asahi, card Z8, hv/docs/plans/phase-asahi/DESIGN.md). It binds to
 * `vmlab,rtkit-test` in the test tree that scripts/asahi-linux.sh makes
 * for the stage z8, and drives the coprocessor through Linux's own RTKit
 * library (drivers/soc/apple/rtkit.c) and mailbox driver: it starts the
 * coprocessor's CPU, boots RTKit, starts the one application endpoint
 * (0x20) and sends it a message, which the test coprocessor echoes. Then
 * it takes the coprocessor down and up again in each way the library has
 * (R5): idle and wake, shutdown and wake, quiesce and wake, and shutdown
 * with a stop and start of the CPU. Each step prints a line that the test
 * of the row reads (crates/vmlab-hv-tests/tests/s1_apple.rs).
 *
 * vmlab-hv is MIT; the module says "Dual MIT/GPL" because the RTKit
 * library exports its functions to GPL-compatible modules only. It is
 * built into the test kernel and is no part of vmlab-hv.
 */

#include <linux/bits.h>
#include <linux/completion.h>
#include <linux/dma-mapping.h>
#include <linux/io.h>
#include <linux/jiffies.h>
#include <linux/module.h>
#include <linux/of.h>
#include <linux/platform_device.h>
#include <linux/soc/apple/rtkit.h>

#define ASC_CPU_CONTROL 0x44
#define ASC_CPU_CONTROL_START BIT(4)
#define TEST_ENDPOINT 0x20

struct vmlab_rtkit_test {
	struct device *dev;
	void __iomem *asc;
	struct apple_rtkit *rtk;
	struct completion echo;
	u64 answer;
};

static void vmlab_rtkit_test_recv(void *cookie, u8 endpoint, u64 message)
{
	struct vmlab_rtkit_test *test = cookie;

	if (endpoint != TEST_ENDPOINT)
		return;
	test->answer = message;
	complete(&test->echo);
}

static const struct apple_rtkit_ops vmlab_rtkit_test_ops = {
	.recv_message = vmlab_rtkit_test_recv,
};

/* Start the endpoint and send it `message`: it must come back. */
static int vmlab_rtkit_test_echo(struct vmlab_rtkit_test *test, u64 message)
{
	int ret;

	if (!apple_rtkit_is_running(test->rtk))
		return -ENODEV;
	ret = apple_rtkit_start_ep(test->rtk, TEST_ENDPOINT);
	if (ret)
		return ret;
	reinit_completion(&test->echo);
	ret = apple_rtkit_send_message(test->rtk, TEST_ENDPOINT, message, NULL,
				       false);
	if (ret)
		return ret;
	if (!wait_for_completion_timeout(&test->echo, msecs_to_jiffies(1000)))
		return -ETIMEDOUT;
	return test->answer == message ? 0 : -EIO;
}

static int vmlab_rtkit_test_step(struct vmlab_rtkit_test *test,
				 const char *step, int ret, u64 message)
{
	if (!ret)
		ret = vmlab_rtkit_test_echo(test, message);
	if (ret)
		dev_err(test->dev, "vmlab rtkit test: %s failed: %d\n", step,
			ret);
	else
		dev_info(test->dev,
			 "vmlab rtkit test: %s: running, endpoint 0x20 echoes %#llx\n",
			 step, message);
	return ret;
}

static void vmlab_rtkit_test_cpu(struct vmlab_rtkit_test *test, bool start)
{
	writel(start ? ASC_CPU_CONTROL_START : 0, test->asc + ASC_CPU_CONTROL);
}

static int vmlab_rtkit_test_probe(struct platform_device *pdev)
{
	struct device *dev = &pdev->dev;
	struct vmlab_rtkit_test *test;
	int ret;

	test = devm_kzalloc(dev, sizeof(*test), GFP_KERNEL);
	if (!test)
		return -ENOMEM;
	test->dev = dev;
	init_completion(&test->echo);

	/* RAM starts at 0x800000000: the buffers are above 4 GiB. */
	ret = dma_set_mask_and_coherent(dev, DMA_BIT_MASK(64));
	if (ret)
		return ret;
	test->asc = devm_platform_ioremap_resource(pdev, 0);
	if (IS_ERR(test->asc))
		return PTR_ERR(test->asc);
	test->rtk = devm_apple_rtkit_init(dev, test, NULL, 0,
					  &vmlab_rtkit_test_ops);
	if (IS_ERR(test->rtk))
		return dev_err_probe(dev, PTR_ERR(test->rtk),
				     "vmlab rtkit test: no RTKit\n");

	vmlab_rtkit_test_cpu(test, true);
	ret = vmlab_rtkit_test_step(test, "boot", apple_rtkit_boot(test->rtk),
				    0x1001);
	if (ret)
		return ret;

	ret = apple_rtkit_idle(test->rtk);
	if (!ret)
		ret = apple_rtkit_wake(test->rtk);
	ret = vmlab_rtkit_test_step(test, "idle and wake", ret, 0x1002);
	if (ret)
		return ret;

	ret = apple_rtkit_shutdown(test->rtk);
	if (!ret)
		ret = apple_rtkit_wake(test->rtk);
	ret = vmlab_rtkit_test_step(test, "shutdown and wake", ret, 0x1003);
	if (ret)
		return ret;

	ret = apple_rtkit_quiesce(test->rtk);
	if (!ret)
		ret = apple_rtkit_wake(test->rtk);
	ret = vmlab_rtkit_test_step(test, "quiesce and wake", ret, 0x1004);
	if (ret)
		return ret;

	ret = apple_rtkit_shutdown(test->rtk);
	if (!ret) {
		vmlab_rtkit_test_cpu(test, false);
		vmlab_rtkit_test_cpu(test, true);
		ret = apple_rtkit_boot(test->rtk);
	}
	ret = vmlab_rtkit_test_step(test, "shutdown and a restart of the CPU",
				    ret, 0x1005);
	if (ret)
		return ret;

	dev_info(dev, "vmlab rtkit test: done\n");
	return 0;
}

static const struct of_device_id vmlab_rtkit_test_of_match[] = {
	{ .compatible = "vmlab,rtkit-test" },
	{}
};
MODULE_DEVICE_TABLE(of, vmlab_rtkit_test_of_match);

static struct platform_driver vmlab_rtkit_test_driver = {
	.driver = {
		.name = "vmlab-rtkit-test",
		.of_match_table = vmlab_rtkit_test_of_match,
	},
	.probe = vmlab_rtkit_test_probe,
};
module_platform_driver(vmlab_rtkit_test_driver);

MODULE_LICENSE("Dual MIT/GPL");
MODULE_DESCRIPTION("The test coprocessor of vmlab-hv's Apple M1 machine");
